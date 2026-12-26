// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C

//! `par` as C: a `for x in v par(r = f(x), n)` loop's queue call runs the worker over the rows
//! into the buffer stack of `loft_keyed.h`, which the loop reads by row and pops — on threads
//! (`loft_par_run`, @PLN203 C4) when the worker's result is a scalar, a text or nothing, else
//! one row after another, each row's result the one a thread would compute.  The interpreter's
//! half is `src/parallel_natives.rs`.

use super::{CType, E, FnWriter, K, as_int, as_ref, as_shape};
use crate::c::c_name;
use crate::data::{Type, Value};
use std::fmt::Write as _;

/// The dense row array a `par` site's scalar results are written into — its C element type and
/// the push that makes it (`loft_par_push_i64` / `_f64` / `_f32`, eight or four bytes a row
/// instead of a `loft_par_slot`) — or `None` for a result kind the slot holds (a text, a
/// record, a function value).
fn dense_rows(shape: CType) -> Option<(&'static str, &'static str)> {
    match shape {
        CType::Int | CType::Bool | CType::Enum | CType::Char => {
            Some(("int64_t", "loft_par_push_i64"))
        }
        CType::Float => Some(("double", "loft_par_push_f64")),
        CType::Single => Some(("float", "loft_par_push_f32")),
        _ => None,
    }
}

/// The store a slice packs its rows in, made by the first of them (`loft_par_pack`).
const PAR_PACK_DECL: &str = "loft_ref loft_pack = loft_ref_null(cx);";

impl FnWriter<'_> {
    /// The parallel natives, or `None` for another.
    pub(super) fn par_native(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let get = |s: &mut Self, f: &str, k: K| -> Result<Option<E>, String> {
            let i = s.expr(&args[0], ind)?;
            Ok(Some(E::new(format!("{f}(cx, {})", as_int(i)?), k)))
        };
        match (name, args) {
            (
                "n_parallel_queue"
                | "n_parallel_queue_text"
                | "n_parallel_queue_ref"
                | "n_parallel_queue_narrow"
                | "n_parallel_queue_fn"
                | "n_parallel_discard",
                [input, esz, _, _, func, rest @ ..],
            ) => {
                // `LOFT_ALLOC_TRACE`'s par region opens here and closes at the drop (D46).
                if name != "n_parallel_discard" {
                    self.line(ind, "(void) LOFT_TRACE_MARK(\"P\");");
                }
                self.par_queue(name, input, esz, &args[3], func, rest, ind)
                    .map(Some)
            }
            ("n_parallel_fold", [input, init, func, threads, rest @ ..]) => self
                .par_fold(input, init, func, threads, rest, ind)
                .map(Some),
            ("n_parallel_buf_get", [_]) => get(self, "loft_par_get", K::Int),
            ("n_parallel_buf_get_float", [_]) => get(self, "loft_par_get_float", K::Float),
            ("n_parallel_buf_get_single", [_]) => get(self, "loft_par_get_single", K::Single),
            ("n_parallel_buf_get_ref", [_]) => get(self, "loft_par_get_ref", K::Ref),
            ("n_parallel_buf_get_fn", [_]) => get(self, "loft_par_get_fn", K::Fn),
            ("n_parallel_buf_get_text", [i]) => {
                let i = self.expr(i, ind)?;
                let t = self.temp(CType::Text);
                self.line(ind, &format!("loft_text_free(cx, &{t});"));
                self.line(
                    ind,
                    &format!("{t} = loft_par_get_text(cx, {});", as_int(i)?),
                );
                Ok(Some(self.held(t, CType::Text)))
            }
            ("n_parallel_buf_get_narrow", [_, _, _]) => {
                let es = self.args(args, ind)?;
                let [i, n, s] = <[E; 3]>::try_from(es)
                    .map_err(|_| "a narrow read without three operands".to_string())?;
                Ok(Some(E::new(
                    format!(
                        "loft_par_get_narrow(cx, {}, {}, {})",
                        as_int(i)?,
                        as_int(n)?,
                        as_int(s)?
                    ),
                    K::Int,
                )))
            }
            (
                "n_parallel_buf_drop"
                | "n_parallel_buf_drop_text"
                | "n_parallel_buf_drop_narrow"
                | "n_parallel_buf_drop_fn",
                [],
            ) => Ok(Some(E::new(
                "(loft_par_drop(cx, 0), (void) LOFT_TRACE_MARK(\"Q\"))",
                K::Void,
            ))),
            ("n_parallel_buf_drop_ref", []) => Ok(Some(E::new(
                "(loft_par_drop(cx, 1), (void) LOFT_TRACE_MARK(\"Q\"))",
                K::Void,
            ))),
            _ => Ok(None),
        }
    }

    /// `n_parallel_queue…(input, element_size, return_size, threads, worker, n_extra,
    /// extra…)`: the worker over every row, each result in the new buffer; the row count.
    /// A worker whose result is a scalar, a text or nothing, with scalar or reference extras,
    /// runs on threads (`loft_par_run`, @PLN203 C4 tier 1); any other runs its rows in order.
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "the queue native's operands, each its own, and its two routes (threads, in order) side by side"
    )]
    fn par_queue(
        &mut self,
        name: &str,
        input: &Value,
        esz: &Value,
        threads: &Value,
        func: &Value,
        rest: &[Value],
        ind: usize,
    ) -> Result<E, String> {
        let esz = Self::literal(esz, "element size")?;
        let d = u32::try_from(Self::literal(func, "worker")?)
            .map_err(|_| "a worker out of range".to_string())?;
        // The extras come before their count, the last operand.
        let extras = rest.split_last().map_or(&[][..], |(_, x)| x);
        let cx = self.cx;
        let def = cx.data.def(d);
        let input = self.expr(input, ind)?;
        let input = as_ref(input)?;
        // Each extra is the worker's next visible parameter, in that parameter's shape: a
        // captured scalar of any kind crosses.
        let shapes: Vec<CType> = def
            .attributes()
            .iter()
            .filter(|a| !a.hidden)
            .skip(1)
            .map(|a| cx.ctype(&a.typedef).unwrap_or(CType::Int))
            .collect();
        let mut extra = Vec::new();
        for (i, x) in extras.iter().enumerate() {
            let e = self.expr(x, ind)?;
            extra.push(as_shape(
                self.cx,
                e,
                shapes.get(i).copied().unwrap_or(CType::Int),
            )?);
        }
        let WorkerCall {
            args: call_args,
            texts: buffers,
            vectors: vec_buffers,
        } = Self::worker_call(cx, d, esz, &extra)?;
        let result_shape = cx
            .ctype(def.returned())
            .ok_or("a par worker whose result has no C shape")?;
        let call = format!("{}({})", c_name(cx.data, d), crate::c::cx_args(&call_args));
        let dense = (name != "n_parallel_discard")
            .then(|| dense_rows(result_shape))
            .flatten();
        let store = match result_shape {
            _ if name == "n_parallel_discard" => {
                self.par_discard(&call, result_shape, d, &vec_buffers)
            }
            _ if let Some((c, _)) = dense => format!("loft_b[loft_i] = ({c}) {call};"),
            CType::Int32 => format!("loft_b[loft_i].i = loft_w64(cx, {call});"),
            CType::Text => format!("loft_b[loft_i].t = loft_par_text_in(cx, {call});"),
            // A result is ADOPTED when it is the queue's (`n_parallel_buf_drop_ref` frees only
            // those): `worker_answers_its_own`.
            CType::Ref => format!(
                "loft_b[loft_i].r = {call}; loft_b[loft_i].adopted = {};",
                u8::from(crate::variants::worker_answers_its_own(cx.data, d))
            ),
            CType::Fn => format!("loft_b[loft_i].fn = {call};"),
            CType::Void => format!("{call};"),
            CType::Tuple(_) => return Err("a par worker returning a tuple".into()),
            CType::Ptr(_) | CType::Tr(_) | CType::TrVec => {
                return Err("a par worker returning a transient value".into());
            }
            // Every scalar kind has its dense row (`dense_rows`).
            CType::Int | CType::Bool | CType::Enum | CType::Char | CType::Float | CType::Single => {
                return Err("a scalar par result without its dense rows".into());
            }
        };
        // @PLN203 C4 tier 2 — a struct or struct-enum record result: its type, to size the
        // result store's rows and copy each worker's record with the claims it owns.
        let record = (result_shape == CType::Ref && name != "n_parallel_discard")
            .then(|| def.returned().heap_def_nr())
            .flatten()
            .map(|r| {
                let kt = cx.data.def(r).known_type();
                (kt, u32::from(cx.stores.enum_parent_size(kt)))
            })
            .filter(|(kt, size)| *kt != u16::MAX && *size > 0);
        let threaded = vec_buffers.is_empty()
            && (name == "n_parallel_discard"
                || record.is_some()
                || matches!(
                    result_shape,
                    CType::Int
                        | CType::Int32
                        | CType::Bool
                        | CType::Enum
                        | CType::Char
                        | CType::Float
                        | CType::Single
                        | CType::Text
                        | CType::Void
                ))
            && shapes.iter().take(extra.len()).all(|c| {
                matches!(
                    c,
                    CType::Int
                        | CType::Int32
                        | CType::Bool
                        | CType::Enum
                        | CType::Char
                        | CType::Float
                        | CType::Single
                        | CType::Ref
                        | CType::Text
                        | CType::Fn
                        | CType::Tuple(_)
                )
            });
        if threaded {
            return self.par_threaded(
                name,
                &input,
                esz,
                threads,
                d,
                &shapes,
                &extra,
                &buffers,
                result_shape,
                record,
                ind,
            );
        }
        let mut store = store;
        let mut row_call = call;
        if !cx.vr_ptr_params(d).is_empty() {
            for (i, c) in shapes.iter().take(extra.len()).enumerate() {
                if matches!(c, CType::Tuple(_)) {
                    let t = self.temp(*c);
                    self.line(ind, &format!("{t} = {};", extra[i]));
                    extra[i] = t;
                }
            }
            let WorkerCall {
                args: call_args, ..
            } = Self::worker_call(cx, d, esz, &extra)?;
            let call = format!("{}({})", c_name(cx.data, d), crate::c::cx_args(&call_args));
            store = match result_shape {
                _ if name == "n_parallel_discard" => {
                    self.par_discard(&call, result_shape, d, &vec_buffers)
                }
                _ if let Some((c, _)) = dense => format!("loft_b[loft_i] = ({c}) {call};"),
                CType::Int32 => format!("loft_b[loft_i].i = loft_w64(cx, {call});"),
                CType::Text => format!("loft_b[loft_i].t = loft_par_text_in(cx, {call});"),
                CType::Ref => format!(
                    "loft_b[loft_i].r = {call}; loft_b[loft_i].adopted = {};",
                    u8::from(crate::variants::worker_answers_its_own(cx.data, d))
                ),
                CType::Fn => format!("loft_b[loft_i].fn = {call};"),
                _ => format!("{call};"),
            };
            row_call = call;
        }
        let packed = self.par_packed(name, result_shape, d);
        if packed.is_some() {
            store = format!("loft_ref loft_r = {row_call};");
        }
        let n = self.temp(CType::Int);
        self.line(ind, &format!("{n} = loft_vec_len(cx, {input});"));
        self.line(ind, "{");
        let (row_c, push) = dense.unwrap_or(("loft_par_slot", "loft_par_push"));
        self.line(
            ind + 1,
            &format!(
                "{row_c} *loft_b = {};",
                if name == "n_parallel_discard" {
                    "0".to_string()
                } else {
                    format!("{push}(cx, {n})")
                }
            ),
        );
        self.line(ind + 1, "(void) loft_b;");
        if packed.is_some() {
            self.line(ind + 1, PAR_PACK_DECL);
        }
        self.line(
            ind + 1,
            &format!("for (int64_t loft_i = 0; loft_i < {n}; loft_i++) {{"),
        );
        self.line(
            ind + 2,
            &format!("loft_ref loft_e = loft_vec_get(cx, {input}, {esz}, loft_i);"),
        );
        self.line(ind + 2, "(void) loft_e;");
        for w in &buffers {
            self.line(ind + 2, &format!("loft_text {w} = {{ 0, 0, 0 }};"));
        }
        for b in &vec_buffers {
            self.line(ind + 2, &format!("loft_ref {b} = loft_ref_null(cx);"));
            self.line(ind + 2, &format!("loft_database(cx, &{b}, 8);"));
        }
        self.line(ind + 2, &store);
        for w in &buffers {
            self.line(ind + 2, &format!("loft_text_free(cx, &{w});"));
        }
        // The buffer made for a vector answer predates the call's snapshot, so the answer it
        // holds reads as pre-existing: it is the row's own store when the answer is in it, and
        // nobody's otherwise (native's `cr_fnref_buf`).  A discarded answer leaves it nobody's.
        for b in &vec_buffers {
            if name == "n_parallel_discard" {
                self.line(ind + 2, &format!("loft_free_ref(cx, {b});"));
            } else if packed.is_some() {
                self.line(
                    ind + 2,
                    &format!("if (loft_r.store_nr != {b}.store_nr) loft_free_ref(cx, {b});"),
                );
            } else {
                self.line(
                    ind + 2,
                    &format!(
                        "if (loft_b[loft_i].r.store_nr == {b}.store_nr) loft_b[loft_i].adopted = 1; else loft_free_ref(cx, {b});"
                    ),
                );
            }
        }
        if let Some(pack) = &packed {
            self.line(ind + 2, pack);
        }
        self.line(ind + 1, "}");
        self.line(ind, "}");
        Ok(E::new(
            if name == "n_parallel_discard" {
                "(void) 0".to_string()
            } else {
                n
            },
            if name == "n_parallel_discard" {
                K::Void
            } else {
                K::Int
            },
        ))
    }
    /// `@FR-C-Adopt`, loft#3048 — the statement that packs the row's result `loft_r` into the store
    /// of its slice (`variants::par_packed_type`, `loft_par_pack`), `None` where a row keeps the
    /// store its worker made.
    fn par_packed(&self, name: &str, shape: CType, d: u32) -> Option<String> {
        if name == "n_parallel_discard" || shape != CType::Ref {
            return None;
        }
        let kt = crate::variants::par_packed_type(self.cx.data, self.cx.stores, d)?;
        self.cx.describe_type(kt);
        Some(format!(
            "loft_par_pack(cx, loft_types, {}, {}, loft_r, &loft_pack, &loft_b[loft_i]);",
            self.cx.type_number(kt),
            self.cx.stores.enum_parent_size(kt)
        ))
    }

    /// `n_parallel_discard`'s row: the worker's result dropped with what it owns — a text, the
    /// texts of a tuple, a record that is the queue's (`worker_answers_its_own`; a store the
    /// caller had stays) — as a dropped call's temporary is released.  `(void) call` leaked them.
    /// A worker that answers a vector writes it into the row's buffer (`bufs`), which the row
    /// frees after the call, so an answer that IS one of those buffers is left to that free
    /// (`@FR-O-Owner`: one store, one release).  `LOFT_C_PAR_DISCARD_FREES_BUFFER=1` drops the
    /// test (STORE_RECORDS.md § Open work).
    fn par_discard(&self, call: &str, shape: CType, d: u32, bufs: &[String]) -> String {
        match shape {
            CType::Text => format!("{{ loft_text loft_t = {call}; loft_text_free(cx, &loft_t); }}"),
            CType::Tuple(id) => {
                let mut texts = Vec::new();
                self.tuple_text_leaves("loft_t", id, &mut texts);
                let frees = texts.iter().fold(String::new(), |mut f, t| {
                    let _ = write!(f, " loft_text_free(cx, &{t});");
                    f
                });
                format!(
                    "{{ {} loft_t = {call};{frees} (void) loft_t; }}",
                    crate::c::held(self.cx, shape)
                )
            }
            CType::Ref if crate::variants::worker_answers_its_own(self.cx.data, d) => {
                // `LOFT_C_PAR_DISCARD_FREES_BUFFER=1` frees the answer whatever it is: the double
                // free this test prevents, re-created for the store records' sweep.
                let bufs = if crate::env_once!(
                    std::env::var_os("LOFT_C_PAR_DISCARD_FREES_BUFFER").is_some()
                ) {
                    &[][..]
                } else {
                    bufs
                };
                let other = bufs.iter().fold(String::new(), |mut c, b| {
                    let _ = write!(c, " && loft_r.store_nr != {b}.store_nr");
                    c
                });
                format!("{{ loft_ref loft_r = {call}; if (1{other}) loft_free_ref(cx, loft_r); }}")
            }
            CType::Ref => format!("(void) {call};"),
            _ => format!("(void) {call};"),
        }
    }

    /// The declarations of the threaded `par` site `id`: its context — the input, the rows of type
    /// `row_c` and one member per extra — its body function and, where it `adopts` its records,
    /// that step.
    fn par_site_decl(&self, id: u32, row_c: &str, extras: &[CType], adopts: bool) {
        let mut decl = format!("typedef struct {{\n    loft_ref in;\n    {row_c} *b;\n");
        for (i, c) in extras.iter().enumerate() {
            let _ = writeln!(decl, "    {} x{i};", crate::c::passed(self.cx, *c));
        }
        let _ = writeln!(
            decl,
            "}} loft_parctx{id};\nstatic void loft_parbody{id}(loft_cx *cx, void *loft_vc, int64_t loft_lo, int64_t loft_hi);"
        );
        if adopts {
            let _ = writeln!(
                decl,
                "static void loft_paradopt{id}(loft_cx *cx, void *loft_vc, int64_t loft_lo, int64_t loft_hi, uint32_t loft_pn);"
            );
        }
        self.cx.gen_decls.borrow_mut().push_str(&decl);
    }

    /// A tier-1 `par` site on threads: its operands in a context struct, its loop over a row
    /// range in a body function (both written before the unit's functions), and the site a
    /// `loft_par_run` over them.  The worker is called with the context's extras in place of
    /// the caller's, and writes only the rows of its range.
    #[expect(
        clippy::too_many_arguments,
        reason = "the site's parts, computed by par_queue, written in the order the unit holds them: the context, the body, the adopt step, the call"
    )]
    fn par_threaded(
        &mut self,
        name: &str,
        input: &str,
        esz: i64,
        threads: &Value,
        d: u32,
        shapes: &[CType],
        extra: &[String],
        buffers: &[String],
        result_shape: CType,
        record: Option<(u16, u32)>,
        ind: usize,
    ) -> Result<E, String> {
        self.cx.threads.set(true);
        let cx = self.cx;
        let id = cx.par_sites.get();
        cx.par_sites.set(id + 1);
        let fields: Vec<String> = (0..extra.len()).map(|i| format!("loft_c->x{i}")).collect();
        let WorkerCall { args, .. } = Self::worker_call(cx, d, esz, &fields)?;
        let call = format!("{}({})", c_name(cx.data, d), crate::c::cx_args(&args));
        let dense = (name != "n_parallel_discard")
            .then(|| dense_rows(result_shape))
            .flatten();
        let store = match result_shape {
            _ if name == "n_parallel_discard" => self.par_discard(&call, result_shape, d, &[]),
            _ if let Some((c, _)) = dense => format!("loft_b[loft_i] = ({c}) {call};"),
            CType::Int32 => format!("loft_b[loft_i].i = loft_w64(cx, {call});"),
            CType::Text => format!("loft_b[loft_i].t = loft_par_text_in(cx, {call});"),
            // As the in-order route: the row's store is ADOPTED when it is the queue's.
            CType::Ref => format!(
                "loft_b[loft_i].r = {call}; loft_b[loft_i].adopted = {};",
                u8::from(crate::variants::worker_answers_its_own(cx.data, d))
            ),
            _ => format!("{call};"),
        };
        let packed = self.par_packed(name, result_shape, d);
        let store = if packed.is_some() {
            format!("loft_ref loft_r = {call};")
        } else {
            store
        };
        let (row_c, push) = dense.unwrap_or(("loft_par_slot", "loft_par_push"));
        self.par_site_decl(
            id,
            row_c,
            &shapes[..extra.len().min(shapes.len())],
            record.is_some(),
        );
        let mut body = format!(
            "\nstatic void loft_parbody{id}(loft_cx *cx, void *loft_vc, int64_t loft_lo, int64_t loft_hi) {{\n    \
             loft_parctx{id} *loft_c = (loft_parctx{id} *) loft_vc;\n    {row_c} *loft_b = loft_c->b;\n    \
             (void) loft_b;\n{}    for (int64_t loft_i = loft_lo; loft_i < loft_hi; loft_i++) {{\n        \
             loft_ref loft_e = loft_vec_get(cx, loft_c->in, {esz}, loft_i);\n        (void) loft_e;\n",
            packed
                .as_ref()
                .map_or(String::new(), |_| format!("    {PAR_PACK_DECL}\n"))
        );
        for w in buffers {
            let _ = writeln!(body, "        loft_text {w} = {{ 0, 0, 0 }};");
        }
        let _ = writeln!(body, "        {store}");
        for w in buffers {
            let _ = writeln!(body, "        loft_text_free(cx, &{w});");
        }
        if let Some(pack) = &packed {
            let _ = writeln!(body, "        {pack}");
        }
        body.push_str("    }\n}\n");
        // STORE_MODEL D46: a record result moves with its store into the caller's table, as the
        // interpreter adopts a worker's stores, its stored references renumbered.
        if let Some((kt, _)) = record {
            cx.describe_type(kt);
            let walked = if packed.is_some() {
                "0xFFFF".to_string()
            } else {
                self.cx.type_number(kt)
            };
            body.push_str(&par_move_fn(id, &walked));
        }
        cx.gen_bodies.borrow_mut().push_str(&body);
        let t = self.expr(threads, ind)?;
        let t = as_int(t)?;
        let n = self.temp(CType::Int);
        self.line(ind, &format!("{n} = loft_vec_len(cx, {input});"));
        self.line(ind, "{");
        let slots = if name == "n_parallel_discard" {
            "0".to_string()
        } else {
            format!("{push}(cx, {n})")
        };
        let mut init = format!("loft_parctx{id} loft_c = {{ {input}, {slots}");
        for x in extra {
            let _ = write!(init, ", {x}");
        }
        init.push_str(" };");
        self.line(ind + 1, &init);
        if record.is_some() {
            self.line(
                ind + 1,
                &format!(
                    "loft_par_run(cx, {n}, {t}, loft_parbody{id}, &loft_c, loft_paradopt{id});"
                ),
            );
        } else {
            self.line(
                ind + 1,
                &format!("loft_par_run(cx, {n}, {t}, loft_parbody{id}, &loft_c, 0);"),
            );
        }
        self.line(ind, "}");
        Ok(if name == "n_parallel_discard" {
            E::new("(void) 0", K::Void)
        } else {
            E::new(n, K::Int)
        })
    }

    /// `parallel_fold(input, init, fold, threads)` (`parallel::run_parallel_fold`): the rows
    /// split into `min(threads, rows)` slices as `par_pool::parallel_workers` splits them, each
    /// folded from `init`, then the partials folded from `init` in slice order — the answer a
    /// fold that is no monoid gets on the interpreter too.
    fn par_fold(
        &mut self,
        input: &Value,
        init: &Value,
        func: &Value,
        threads: &Value,
        rest: &[Value],
        ind: usize,
    ) -> Result<E, String> {
        if rest.iter().any(|x| !matches!(x.unspan(), Value::Int(0))) {
            return Err("a par fold with extra arguments".into());
        }
        let d = u32::try_from(Self::literal(func, "fold")?)
            .map_err(|_| "a fold out of range".to_string())?;
        let def = self.cx.data.def(d);
        if def.attributes().len() != 2 || self.cx.ctype(def.returned()) != Some(CType::Int) {
            return Err("a par fold whose function is not fold(integer, integer)".into());
        }
        let f = c_name(self.cx.data, d);
        let es = self.args(&[input, init, threads], ind)?;
        let [input, init, threads] =
            <[E; 3]>::try_from(es).map_err(|_| "a par fold without its operands".to_string())?;
        let (input, init, threads) = (as_ref(input)?, as_int(init)?, as_int(threads)?);
        let r = self.temp(CType::Int);
        self.line(ind, "{");
        self.line(
            ind + 1,
            &format!("uint64_t loft_n = (uint64_t) loft_vec_len(cx, {input});"),
        );
        self.line(
            ind + 1,
            &format!("uint64_t loft_t = (uint64_t) (int64_t) (int32_t) {threads};"),
        );
        self.line(ind + 1, "if (loft_t < 1) loft_t = 1;");
        self.line(
            ind + 1,
            "if (loft_t > (loft_n > 1 ? loft_n : 1)) loft_t = loft_n > 1 ? loft_n : 1;",
        );
        self.line(ind + 1, &format!("{r} = {init};"));
        self.line(ind + 1, "if (loft_n > 0) {");
        self.line(
            ind + 2,
            "for (uint64_t loft_k = 0; loft_k < loft_t; loft_k++) {",
        );
        self.line(ind + 3, &format!("int64_t loft_p = {init};"));
        self.line(
            ind + 3,
            "for (uint64_t loft_i = loft_k * loft_n / loft_t; loft_i < (loft_k + 1) * loft_n / loft_t; loft_i++)",
        );
        self.line(
            ind + 4,
            &format!(
                "loft_p = {f}(cx, loft_p, loft_i64_bits(cx, loft_par_arg(cx, loft_vec_get(cx, {input}, 8, (int64_t) loft_i), 8)));"
            ),
        );
        self.line(ind + 3, &format!("{r} = {f}(cx, {r}, loft_p);"));
        self.line(ind + 2, "}");
        self.line(ind + 1, "}");
        self.line(ind, "}");
        Ok(E::new(r, K::Int))
    }

    /// The worker's arguments: the row first, then the extras for its next visible parameters,
    /// a work buffer for each hidden text, a buffer for a hidden heap result.
    fn worker_call(
        cx: &crate::c::Cx<'_>,
        d: u32,
        esz: i64,
        extra: &[String],
    ) -> Result<WorkerCall, String> {
        let def = cx.data.def(d);
        let mut call_args = Vec::new();
        let mut buffers = Vec::new();
        // A vector result's buffer is minted per row (a record result mints its own from null).
        let mut vec_buffers = Vec::new();
        let mut visible = 0;
        // A tuple row the worker takes by pointer (`Cx::vr_ptr_params`) goes as the address of
        // its compound literal.
        let by_ptr = cx.vr_ptr_params(d);
        for (i, a) in def.attributes().iter().enumerate() {
            if a.hidden {
                match a.typedef.base() {
                    Type::RefVar(t) if matches!(t.base(), Type::Text(_)) => {
                        let w = format!("loft_w{}", buffers.len());
                        call_args.push(format!("&{w}"));
                        buffers.push(w);
                    }
                    Type::Vector(..) => {
                        let b = format!("loft_rb{}", vec_buffers.len());
                        call_args.push(b.clone());
                        vec_buffers.push(b);
                    }
                    Type::Reference(..) | Type::Enum(_, true, _) => {
                        call_args.push("loft_ref_null(cx)".into());
                    }
                    _ => return Err("a par worker with a hidden parameter of another kind".into()),
                }
                continue;
            }
            if visible == 0 {
                let c = cx
                    .ctype(&a.typedef)
                    .ok_or("a par worker over rows of no C shape")?;
                // A primitive row goes by its stored bits (`read_primitive_at`).
                let bits = format!("loft_par_arg(cx, loft_e, {esz})");
                call_args.push(match c {
                    CType::Ref => "loft_e".into(),
                    CType::Text => "loft_get_text(cx, loft_e, 0)".into(),
                    CType::Int => format!("loft_i64_bits(cx, {bits})"),
                    CType::Int32 => format!("loft_n32(cx, loft_i64_bits(cx, {bits}))"),
                    CType::Float => format!("loft_f64(cx, {bits})"),
                    CType::Single => format!("loft_f32(cx, (uint32_t) {bits})"),
                    CType::Char => format!("(uint32_t) {bits}"),
                    CType::Bool | CType::Enum => format!("(uint8_t) {bits}"),
                    // A function row is its definition number.
                    CType::Fn => format!("loft_fn_of(cx, (int64_t) (uint32_t) {bits})"),
                    CType::Tuple(_) => {
                        let x = stored_value(cx, "loft_e", a.typedef.base())
                            .ok_or("a par worker over rows of tuples holding references")?;
                        if by_ptr.contains(&i) {
                            format!("&{x}")
                        } else {
                            x
                        }
                    }
                    CType::Ptr(_) | CType::Tr(_) | CType::TrVec => {
                        return Err("a par worker over transient rows".into());
                    }
                    CType::Void => return Err("a par worker over rows of nothing".into()),
                });
            } else {
                let x = extra
                    .get(visible - 1)
                    .cloned()
                    .ok_or("a par worker with more parameters than extras")?;
                call_args.push(if by_ptr.contains(&i) {
                    format!("&{x}")
                } else {
                    x
                });
            }
            visible += 1;
        }
        Ok(WorkerCall {
            args: call_args,
            texts: buffers,
            vectors: vec_buffers,
        })
    }
}

/// A worker call's operands, and the buffers made for it per row.
struct WorkerCall {
    args: Vec<String>,
    texts: Vec<String>,
    vectors: Vec<String>,
}

/// The value of type `tp` stored at place `at` (a `loft_ref` expression), as its C shape: a
/// scalar through its field getter — a narrow integer through its kind's, with its `min` — and
/// a tuple member by member at the offsets of its `__tuple<…>` record, a text lent.  `None` for
/// a kind held by reference (a record).
fn stored_value(cx: &crate::c::Cx<'_>, at: &str, tp: &Type) -> Option<String> {
    Some(match tp.base() {
        Type::Integer(_) => match crate::data::NarrowSlot::of_type(tp) {
            Some(n) => {
                let f = match n.get_op() {
                    "OpGetByte" => "loft_get_byte",
                    "OpGetByteNullable" => "loft_get_byte_nullable",
                    "OpGetShort" => "loft_get_short",
                    _ => "loft_get_short_raw",
                };
                format!("{f}(cx, {at}, 0, INT64_C({}))", n.min)
            }
            None => format!("loft_get_int(cx, {at}, 0)"),
        },
        Type::Float => format!("loft_get_float(cx, {at}, 0)"),
        Type::Single => format!("loft_get_single(cx, {at}, 0)"),
        Type::Boolean => format!("loft_get_bool(cx, {at}, 0)"),
        Type::Character => format!("loft_get_char(cx, {at}, 0)"),
        Type::Enum(_, false, _) => format!("loft_get_enum(cx, {at}, 0)"),
        // A tuple parameter's text is the caller's — the callee copies one it writes — so the
        // row lends the stored bytes.
        Type::Text(_) => format!("loft_text_lend(cx, loft_get_text(cx, {at}, 0))"),
        Type::Tuple(elems) => {
            let offsets = crate::data::stored_tuple_offsets(cx.data, cx.stores, elems)?;
            let CType::Tuple(id) = cx.ctype(tp)? else {
                return None;
            };
            let members = elems
                .iter()
                .zip(&offsets)
                .map(|(e, o)| stored_value(cx, &format!("loft_field(cx, {at}, {o})"), e.base()))
                .collect::<Option<Vec<_>>>()?;
            format!("((loft_tup{id}) {{ {} }})", members.join(", "))
        }
        _ => return None,
    })
}

/// STORE_MODEL D46 — a record site's adopt step: each row whose record lies in a store the worker
/// made takes that store into the caller's table, its stored references renumbered
/// (`loft_par_move_rows`), as the interpreter's `adopt_worker_excess` + `rebase_walk_record`.
fn par_move_fn(id: u32, kt: &str) -> String {
    format!(
        "\nstatic void loft_paradopt{id}(loft_cx *cx, void *loft_vc, int64_t loft_lo, int64_t loft_hi, uint32_t loft_pn) {{\n    \
                 loft_par_move_rows(cx, loft_types, loft_ntypes, {kt}, ((loft_parctx{id} *) loft_vc)->b, loft_lo, loft_hi, loft_pn);\n}}\n"
    )
}
