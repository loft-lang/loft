// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C
//! Function values in C.  A value is a `loft_fn` — the definition it names and the closure
//! record a capturing lambda reads — and a call through one goes to the dispatcher of its
//! signature, `loft_call_<code>` (`Cx::sig_code`), which switches on the definition number as the interpreter's
//! `State::fn_call_ref` does.  A dispatcher's arms are every function the unit uses as a value
//! whose visible parameters and result have the signature's shapes.
use super::{CType, Cx, c_name, held, passed};
use crate::data::Type;
use std::fmt::Write as _;

impl Cx<'_> {
    /// The number of the dispatcher for these parameter and result shapes, made on first use.
    pub(crate) fn fn_sig(&self, params: Vec<(CType, u8)>, ret: CType) -> usize {
        let mut sigs = self.fn_sigs.borrow_mut();
        if let Some(i) = sigs.iter().position(|(p, r)| *p == params && *r == ret) {
            return i;
        }
        sigs.push((params, ret));
        sigs.len() - 1
    }

    /// The code dispatcher `id` is named by (`loft_call_<code>`, its up-call `loft_up_<code>`):
    /// each parameter's passing mode and shape, then the result's.  Named from its shapes, not
    /// numbered by first use, so a unit that calls through a function value names the same
    /// dispatcher whatever other units call (@PLN249 B8).
    pub(crate) fn sig_code(&self, id: usize) -> String {
        let sigs = self.fn_sigs.borrow();
        let (params, ret) = &sigs[id];
        let mut code = String::new();
        for (c, mode) in params {
            let _ = write!(code, "{mode}{}", self.shape_code(*c));
        }
        code.push('_');
        code.push_str(&self.shape_code(*ret));
        code
    }

    /// `d` used as a value: a dispatcher arm for it, and the C value that names it.
    pub(crate) fn fn_value(&self, d: u32) -> String {
        self.fn_values.borrow_mut().insert(d);
        // A hosted unit's value names the function as the interpreter numbers it.
        if self.open {
            format!("loft_fn_of(cx, loft_fhost(cx, INT64_C({d})))")
        } else {
            format!("loft_fn_of(cx, {})", self.fn_number(d))
        }
    }

    /// The number a function value of `d` carries, as the unit writes it.  A split build's unit
    /// names it by a constant the shared unit defines (`loft_fnid_<name>`): the number is the
    /// whole program's, and a unit compiled apart from the others cannot know it (@PLN249 B8).
    /// Its dispatcher is made with it, so the function stays named by the unit that links them,
    /// whichever unit calls through a value of its signature.
    pub(crate) fn fn_number(&self, d: u32) -> String {
        if !self.split_units.get() {
            return format!("INT64_C({d})");
        }
        self.fn_ids.borrow_mut().insert(d);
        if let Some((params, ret)) = self.value_signature(d, 0) {
            self.fn_sig(
                params
                    .into_iter()
                    .map(|(c, link)| (c, u8::from(link)))
                    .collect(),
                ret,
            );
        }
        format!("loft_fnid_{}", super::c_name(self.data, d))
    }

    /// Is `d` a function a value can name (rather than an integer that happens to be one)?
    pub(crate) fn is_function(&self, d: i32) -> bool {
        u32::try_from(d).is_ok_and(|d| {
            d < self.data.definitions()
                && matches!(self.data.def(d).def_type(), crate::data::DefType::Function)
        })
    }

    /// The shapes of the visible parameters — each with whether it is a `&` link, passed as
    /// the address of the caller's variable — and the result of `d`, when each has one.
    fn value_signature(&self, d: u32, vis_places: u64) -> Option<(Vec<(CType, bool)>, CType)> {
        let def = self.data.def(d);
        let mut attr_places = 0u64;
        let mut vis = 0usize;
        for (i, a) in def.attributes().iter().enumerate() {
            if !a.hidden && a.name != "__closure" {
                if vis < 64 && vis_places & (1 << vis) != 0 && i < 64 {
                    attr_places |= 1 << i;
                }
                vis += 1;
            }
        }
        let params = def
            .attributes()
            .iter()
            .filter(|a| !a.hidden && a.name != "__closure")
            .map(|a| match a.typedef.base() {
                Type::RefVar(inner) => self
                    .ctype(inner)
                    .filter(|c| *c != CType::Void)
                    .map(|c| (c, true)),
                tp => self
                    .ctype(tp)
                    .filter(|c| *c != CType::Void)
                    .map(|c| (c, false)),
            })
            .collect::<Option<Vec<_>>>()?;
        // `@FR-I-Break` — the flags of the `#break` parameters follow the visible ones, as the
        // call through the value hands them.
        let mut params = params;
        params.extend(
            def.attributes()
                .iter()
                .filter(|a| a.hidden && a.name.starts_with("__brk_"))
                .map(|_| (CType::Bool, true)),
        );
        Some((params, self.return_ctype(d, attr_places)?))
    }

    /// Every dispatcher, after the prototypes of `fns`, the functions the unit writes.
    #[expect(
        clippy::too_many_lines,
        reason = "one dispatcher's prologue, argument pops and answer, in order"
    )]
    pub(crate) fn dispatch_code(&self, fns: &[u32]) -> Result<String, String> {
        let sigs = self.fn_sigs.borrow().clone();
        let values = self.fn_values.borrow().clone();
        let mut out = String::new();
        let with_buf = self.fn_sigs_buf.borrow().clone();
        let variants = sigs.iter().enumerate().flat_map(|(id, s)| {
            std::iter::once((id, s, false)).chain(with_buf.contains(&id).then_some((id, s, true)))
        });
        for (id, (params, ret), buf) in variants {
            let code = self.sig_code(id);
            let mut list: Vec<String> = std::iter::once("loft_fn f".to_string())
                .chain(params.iter().enumerate().map(|(i, (c, mode))| match mode {
                    2 => format!("loft_ref a{i}"),
                    1 => format!("{} *a{i}", held(self, *c)),
                    _ => format!("{} a{i}", passed(self, *c)),
                }))
                .collect();
            // `@FR-R-FnRefBuffer`: the caller's store, handed to a target's record buffer.
            if buf {
                list.push("loft_ref rb".to_string());
            }
            // `@PLN206` — in a hosted unit, a function value the interpreter handed in names the
            // program's function: the call goes back to the interpreter (`loft_up_<code>`).
            let up = upcall_shapes(params, *ret);
            if up && !buf {
                let proto: Vec<String> = std::iter::once("loft_fn f".to_string())
                    .chain(
                        params
                            .iter()
                            .enumerate()
                            .map(|(i, (c, _))| format!("{} a{i}", passed(self, *c))),
                    )
                    .collect();
                let _ = writeln!(
                    out,
                    "\n#ifdef LOFT_HOSTED\nstatic {} loft_up_{code}(loft_cx *cx, {});\n#endif",
                    held(self, *ret),
                    proto.join(", ")
                );
            }
            // A split build's dispatchers are the link's: kept with external linkage whether or
            // not a unit of this build calls through them, so every function they name is kept
            // too, as a unit compiled apart from the callers must keep it (@PLN249 B8).
            let storage = if self.split_units.get() {
                ""
            } else {
                "static "
            };
            let _ = writeln!(
                out,
                "\n{storage}{} loft_call_{code}{}(loft_cx *cx, {}) {{",
                held(self, *ret),
                if buf { "b" } else { "" },
                list.join(", ")
            );
            // Kept with no function of this signature to call, its switch reads neither the
            // context nor the arguments: said used, so the lint reports none of them.
            if self.split_units.get() {
                out.push_str("    (void) cx;\n");
                for i in 0..params.len() {
                    let _ = writeln!(out, "    (void) a{i};");
                }
            }
            // A hosted unit's value carries the interpreter's number: the unit's own function is
            // found by it, any other is the program's, called in the interpreter.
            out.push_str("#ifdef LOFT_HOSTED\n    int64_t loft_ud = loft_funit(cx, f.d);\n");
            if up {
                let args: Vec<String> = std::iter::once("f".to_string())
                    .chain((0..params.len()).map(|i| format!("a{i}")))
                    .collect();
                // A record answer the interpreter made is the caller's (`@FR-O-Opaque`).
                let call = format!("loft_up_{code}({})", super::cx_args(&args));
                let body = if *ret == CType::Void {
                    format!("{call}; return;")
                } else {
                    format!("return {call};")
                };
                let _ = writeln!(
                    out,
                    "    if (loft_ud < 0 && f.d >= 0 && f.d != LOFT_NULL) {{ {body} }}"
                );
            }
            out.push_str("    switch (loft_ud) {\n#else\n    switch (f.d) {\n#endif\n");
            // A place is a link the arm hands to the place twin.
            let linked: Vec<(CType, bool)> = params
                .iter()
                .map(|(c, m)| (*c, matches!(m, 1 | 2)))
                .collect();
            let places: Vec<bool> = params.iter().map(|(_, m)| *m == 2).collect();
            let vis_places: u64 = places
                .iter()
                .enumerate()
                .filter(|&(i, &p)| i < 64 && p)
                .fold(0u64, |m, (i, _)| m | (1 << i));
            let handed: u64 = params
                .iter()
                .take(64)
                .enumerate()
                .filter(|(_, (_, m))| *m == 3)
                .fold(0, |m, (i, _)| m | (1 << i));
            for &d in &values {
                if self.value_signature(d, vis_places).as_ref() != Some(&(linked.clone(), *ret)) {
                    continue;
                }
                if places.contains(&true) && !fns.contains(&d) {
                    return Err(format!(
                        "a store place handed to a & parameter of {}",
                        self.data.def(d).original_name()
                    ));
                }
                // A native named as a value: its C function, called with the visible arguments.
                if !fns.contains(&d)
                    && let Some(c) = super::plain_native(super::runtime_name(self.data, d))
                {
                    let args: Vec<String> = (0..params.len()).map(|i| format!("a{i}")).collect();
                    let call = format!("{c}({})", super::cx_args(&args));
                    if *ret == CType::Void {
                        let _ = writeln!(out, "    case INT64_C({d}): {call}; return;");
                    } else {
                        let _ = writeln!(out, "    case INT64_C({d}): return {call};");
                    }
                    continue;
                }
                if !fns.contains(&d) {
                    return Err(format!(
                        "a function value {} the unit does not write",
                        self.data.def(d).original_name()
                    ));
                }
                let to = if handed == 0 {
                    d
                } else {
                    self.data.owning_instance(d, handed)
                };
                self.dispatch_arm(&mut out, d, to, *ret, &places, buf)?;
            }
            out.push_str("    default:\n        break;\n    }\n");
            // An absent value, or one naming no function of this signature: the result's null.
            match ret {
                CType::Void => out.push_str("}\n"),
                CType::Text => {
                    out.push_str("    return loft_text_own(cx, loft_null_text(cx));\n}\n")
                }
                c => {
                    let _ = writeln!(
                        out,
                        "    {{ {} r = {}; return r; }}\n}}",
                        held(self, *c),
                        self.initial(*c)
                    );
                }
            }
        }
        Ok(out)
    }

    /// `@PLN206` — a hosted unit's call of a function value the interpreter handed in, one per
    /// signature that can cross (`upcall_shapes`): each argument in a `LibArg` slot, the call
    /// made by the interpreter (`HostTable::call_ref`), the answer read back.  The interpreter's
    /// table may move under the call: the unit reads it again after.
    pub(crate) fn upcall_code(&self) -> String {
        let mut out = self.fn_number_code();
        let sigs = self.fn_sigs.borrow().clone();
        for (id, (params, ret)) in sigs.iter().enumerate() {
            if !upcall_shapes(params, *ret) {
                continue;
            }
            let code = self.sig_code(id);
            let list: Vec<String> = std::iter::once("loft_fn f".to_string())
                .chain(
                    params
                        .iter()
                        .enumerate()
                        .map(|(i, (c, _))| format!("{} a{i}", passed(self, *c))),
                )
                .collect();
            let n = params.len();
            let _ = writeln!(
                out,
                "\nstatic {} loft_up_{code}(loft_cx *cx, {}) {{\n    unsigned char la[{} * LOFT_LA_SIZE], cl[LOFT_LA_SIZE], r[LOFT_LA_SIZE];\n    \
                 memset(la, 0, sizeof la);\n    memset(cl, 0, sizeof cl);\n    memset(r, 0, sizeof r);\n    loft_la_set_ref(cx, cl, f.clos);",
                held(self, *ret),
                list.join(", "),
                n.max(1)
            );
            for (i, (c, _)) in params.iter().enumerate() {
                let at = format!("la + {i} * LOFT_LA_SIZE");
                let _ = writeln!(
                    out,
                    "    {}",
                    match c {
                        CType::Int => format!("loft_la_set_bits(cx, {at}, a{i});"),
                        CType::Bool => format!("loft_la_set_bits(cx, {at}, (int64_t) a{i});"),
                        CType::Float => format!(
                            "{{ int64_t b; memcpy(&b, &a{i}, 8); loft_la_set_bits(cx, {at}, b); }}"
                        ),
                        CType::Text => format!("loft_la_set_text(cx, {at}, a{i});"),
                        _ => format!("loft_la_set_ref(cx, {at}, a{i});"),
                    }
                );
            }
            let _ = writeln!(
                out,
                "    loft_host_call_ref(cx->host_stores, (uint32_t) f.d, cl, la, {n}, r);\n    loft_host_sync(cx);"
            );
            let _ = writeln!(
                out,
                "    {}\n}}",
                match ret {
                    CType::Void => "return;".to_string(),
                    CType::Int => "return loft_la_bits(cx, r, 0);".to_string(),
                    CType::Bool => "return (uint8_t) loft_la_bits(cx, r, 0);".to_string(),
                    CType::Float => "return loft_f64(cx, loft_la_bits(cx, r, 0));".to_string(),
                    CType::Text => "return loft_text_own(cx, loft_la_text(cx, r, 0));".to_string(),
                    _ => "return loft_la_ref(cx, r, 0);".to_string(),
                }
            );
        }
        out
    }

    /// `@PLN206` — a hosted unit's function numbers as the interpreter's: each function the unit
    /// uses as a value, by key (`lib_ids::fn_key`), asked of the interpreter at
    /// `loft_shared_init` (`HostTable::fn_id`, `loft_map_fns`).  A function the interpreter has
    /// no number for keeps the unit's.
    fn fn_number_code(&self) -> String {
        let values: Vec<u32> = self.fn_values.borrow().iter().copied().collect();
        let n = values.len();
        let mut out = String::from(
            "\n/* `@PLN206` — the interpreter's number of each function the unit names as a value. */\n",
        );
        let _ = writeln!(
            out,
            "static const char *const loft_fkeys[{}] = {{",
            n.max(1)
        );
        for &d in &values {
            let key = crate::lib_ids::fn_key(self.data, d);
            let _ = writeln!(out, "    {},", super::body::c_string(&key));
        }
        let _ = writeln!(out, "}};");
        let unit: Vec<String> = values.iter().map(|d| format!("INT64_C({d})")).collect();
        let _ = writeln!(
            out,
            "static const int64_t loft_funits[{}] = {{ {} }};\nstatic int64_t loft_fhosts[{}];",
            n.max(1),
            if unit.is_empty() {
                "0".to_string()
            } else {
                unit.join(", ")
            },
            n.max(1)
        );
        let _ = writeln!(
            out,
            "static loft_word loft_fhost(loft_cx *cx, loft_word d) {{\n    for (uint32_t i = 0; i < {n}u; i++) if (loft_funits[i] == d) return loft_fhosts[i];\n    return d;\n}}\n\
             static loft_word loft_funit(loft_cx *cx, loft_word h) {{\n    for (uint32_t i = 0; i < {n}u; i++) if (loft_fhosts[i] == h) return loft_funits[i];\n    return -1;\n}}\n\
             typedef uint32_t (*loft_fn_id_fn)(const void *ids, const uint8_t *key, size_t len);\n\
             static void loft_map_fns(loft_cx *cx, const unsigned char *loft_t, const void *loft_ids) {{\n    \
             loft_fn_id_fn id;\n    memcpy(&id, loft_t + LOFT_HT_FN_ID, sizeof id);\n    \
             for (uint32_t i = 0; i < {n}u; i++) {{\n        uint32_t h = id(loft_ids, (const uint8_t *) loft_fkeys[i], strlen(loft_fkeys[i]));\n        \
             loft_fhosts[i] = h == 0xFFFFFFFFu ? loft_funits[i] : (int64_t) h;\n    }}\n}}"
        );
        out
    }

    /// `loft_drop_closure` (`State::drop_fn_ref`): a function value's closure record releases
    /// what it captured through its type's drop cascade — the hooks of the captured values run
    /// there.  A value with no record, or one in a freed store, releases nothing.
    pub(crate) fn drop_code(&self, fns: &[u32]) -> String {
        let mut out = String::from(
            "\nstatic void loft_drop_closure(loft_cx *cx, loft_fn f) {\n    if (!loft_store_live(cx, f.clos)) return;\n\
             #ifdef LOFT_HOSTED\n    int64_t loft_ud = loft_funit(cx, f.d);\n    if (loft_ud < 0) return; /* the interpreter's closure */\n    switch (loft_ud) {\n\
             #else\n    switch (f.d) {\n#endif\n",
        );
        for &d in self.fn_values.borrow().iter() {
            let cascade = self.data.drop_cascade_nr(self.data.def(d).closure_record());
            if cascade != u32::MAX && fns.contains(&cascade) {
                let _ = writeln!(
                    out,
                    "    case INT64_C({d}): {}(cx, f.clos); return;",
                    c_name(self.data, cascade)
                );
            }
        }
        out.push_str("    default:\n        return;\n    }\n}\n");
        out
    }

    /// The function an arm calls for `d` handed store places at `mask`, and the mask of its
    /// place twin: a text place goes to the IR's own store instance (`n_app@st1`,
    /// `parser/store_text.rs`), which reads and writes the field; any other place to the place
    /// twin of the function the arm calls.
    fn arm_callee(&self, d: u32, mask: u64) -> Result<crate::twins::TwinKey, String> {
        let def = self.data.def(d);
        let text_bits = def
            .attributes()
            .iter()
            .enumerate()
            .filter(|(i, a)| {
                mask & (1 << i) != 0
                    && matches!(a.typedef.base(),
                        Type::RefVar(t) if matches!(t.base(), Type::Text(_)))
            })
            .fold(0u64, |m, (i, _)| m | (1 << i));
        let mut callee = d;
        if text_bits != 0 {
            callee = self.data.store_text_instance(d, text_bits);
            if callee == u32::MAX {
                return Err(format!(
                    "a text place handed to {} through a function value",
                    def.original_name()
                ));
            }
        }
        let mut mask = mask & !text_bits;
        if mask != 0 {
            if let Some(why) = self.place_refused(callee) {
                return Err(why);
            }
            mask |= self.place_form(callee);
        }
        let key = crate::twins::TwinKey::from_places(callee, mask);
        if !key.is_plain() {
            self.request_twin(key.clone());
        }
        Ok(key)
    }

    /// The arm calling `d`: its visible parameters in order, the value's closure, a text
    /// result's work buffer made for the call and released after it, and a return buffer as a
    /// fn-ref dispatch hands one (PLAN51 V-c): the null sentinel for a
    /// record or a work buffer — the callee mints its own store — and, for a vector return, a
    /// vector store made for the call, kept when the result IS it and freed otherwise
    /// (`State::fn_return`'s rule, loft#1179).
    #[expect(clippy::too_many_lines)]
    fn dispatch_arm(
        &self,
        out: &mut String,
        value: u32,
        d: u32,
        ret: CType,
        places: &[bool],
        buf: bool,
    ) -> Result<(), String> {
        let def = self.data.def(d);
        let mut args = Vec::new();
        let mut mask = 0u64;
        let mut buffers = Vec::new();
        let mut visible = 0;
        let vec_buf = match def.returned().ret_promo_base() {
            Type::Vector(elm, _) => {
                let tp = self.data.name_type(&self.data.vector_wrapper_name(elm), 0);
                (tp != u16::MAX).then_some(tp)
            }
            _ => None,
        };
        let mut uses_vec_buf = false;
        let mut rb_used = false;
        let n_visible = def
            .attributes()
            .iter()
            .filter(|a| !a.hidden && a.name != "__closure")
            .count();
        let mut flags = 0;
        // `@FR-R-ValueRecord`'s pointer clause: a tuple the callee takes by address.
        let by_ptr = self.vr_ptr_params(d);
        for (i, a) in def.attributes().iter().enumerate() {
            if a.name == "__closure" {
                args.push("f.clos".to_string());
            } else if a.hidden && a.name.starts_with("__brk_") {
                // `@FR-I-Break` — the caller's flag, after the visible arguments.
                args.push(format!("a{}", n_visible + flags));
                flags += 1;
            } else if !a.hidden {
                if places.get(visible) == Some(&true) {
                    mask |= 1 << i;
                }
                let amp = if by_ptr.contains(&i) { "&" } else { "" };
                args.push(format!("{amp}a{visible}"));
                visible += 1;
            } else if matches!(a.typedef.base(), Type::RefVar(t) if matches!(t.base(), Type::Text(_)))
            {
                let w = format!("w{}", buffers.len());
                args.push(format!("&{w}"));
                buffers.push(w);
            } else if a.work_buffer {
                args.push("loft_ref_null(cx)".to_string());
            } else if !matches!(a.typedef, Type::Optional(_))
                && matches!(
                    a.typedef.base(),
                    Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                )
            {
                if vec_buf.is_some() && ret == CType::Ref {
                    uses_vec_buf = true;
                    args.push("hb".to_string());
                } else if buf
                    && !rb_used
                    && ret == CType::Ref
                    && matches!(
                        (a.typedef.base(), def.returned().base()),
                        (Type::Reference(x, _), Type::Reference(y, _)) if x == y
                    )
                {
                    // `@FR-R-FnRefBuffer`: the record buffer is the caller's store.
                    rb_used = true;
                    args.push("rb".to_string());
                } else {
                    args.push("loft_ref_null(cx)".to_string());
                }
            } else {
                return Err(format!(
                    "a function value {} with a hidden {} buffer",
                    def.original_name(),
                    a.name
                ));
            }
        }
        let key = self.arm_callee(d, mask)?;
        // The variables that go with a place to the form other files call (`Cx::spill`).
        let mut spilled = Vec::new();
        let mut answered = None;
        for (i, a) in def.attributes().iter().enumerate() {
            if i > 63 || key.assume.place_mask() & !mask & (1 << i) == 0 {
                continue;
            }
            let Type::RefVar(tp) = a.typedef.base() else {
                continue;
            };
            let place = format!("p{i}");
            let address = std::mem::replace(&mut args[i], place.clone());
            let named = if def.returned_ref_param == u16::MAX {
                0
            } else {
                usize::from(def.returned_ref_param)
            };
            if def.returned_ref && named == i {
                answered = Some(address.clone());
            }
            let c = self.ctype(tp).ok_or("a `&` parameter of no C shape")?;
            spilled.push((super::place_form::Spilled { address, tp, place }, c));
        }
        let spill = if spilled.is_empty() {
            None
        } else {
            Some(super::place_form::spill("ps", &spilled)?)
        };
        let call = format!(
            "{}({})",
            super::spell_twin(self.data, &key),
            super::cx_args(&args)
        );
        let _ = write!(out, "    case INT64_C({value}): {{");
        for w in &buffers {
            let _ = write!(out, " loft_text {w} = {{ 0, 0, 0 }};");
        }
        // The answer is the caller's: the body a function value names answers the buffer the
        // call hands it, or a store of its own, on every exit (`@FR-O-Opaque`).
        let vec_tp = vec_buf.filter(|_| uses_vec_buf && ret == CType::Ref);
        if let Some(tp) = vec_tp {
            // The wrapper is made through the unit's type table, which a unit writes only for
            // the types it registers: one whose only use of the table is this call wrote none.
            self.copy_type(tp)?;
            let _ = write!(
                out,
                " loft_ref hb = loft_ref_null(cx); loft_database_wrapper(cx, loft_types, &hb, {}, {tp_c});",
                self.stores.size(tp),
                tp_c = self.type_number(tp)
            );
        }
        if let Some(s) = &spill {
            let _ = write!(out, " loft_ref ps;");
            for (v, _) in &spilled {
                let _ = write!(out, " loft_ref {};", v.place);
            }
            let _ = write!(out, " {}", s.before.join(" "));
        }
        if ret == CType::Void {
            let _ = write!(out, " {call};");
        } else if let Some(address) = answered {
            let _ = write!(out, " {call}; {} r = {address};", held(self, ret));
        } else {
            let _ = write!(out, " {} r = {call};", held(self, ret));
        }
        if let Some(s) = &spill {
            let _ = write!(out, " {}", s.after.join(" "));
        }
        for w in &buffers {
            let _ = write!(out, " loft_text_free(cx, &{w});");
        }
        if ret == CType::Void {
            out.push_str(" return; }\n");
        } else {
            out.push_str(" return r; }\n");
        }
        Ok(())
    }
}

/// Can a call of a function value of these shapes go back to the interpreter
/// (`fnref::upcall_carries`): each parameter a full-width integer, a float, a boolean, a text or
/// a store reference, passed by value, and the answer one of those or nothing.
fn upcall_shapes(params: &[(CType, u8)], ret: CType) -> bool {
    let carried = |c: CType| {
        matches!(
            c,
            CType::Int | CType::Float | CType::Bool | CType::Text | CType::Ref
        )
    };
    params.iter().all(|(c, m)| *m == 0 && carried(*c)) && (ret == CType::Void || carried(ret))
}
