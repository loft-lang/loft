// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I74 — CDylib extension loader: the `#c` direct C-ABI caller.

//! The interpreter's caller for a `#c` binding.
//!
//! The `--native` backend hands the declared signature to rustc, which emits a
//! typed `extern "C"` and gets the ABI right by construction. The interpreter
//! has no compiler at the call site, so it resolves the symbol and calls it
//! through a **fixed set of per-arity trampolines** — `extern "C" fn(u64, …) -> u64`
//! (plus `f64` and `f32` return ladders) — with every integer-class argument
//! collapsed into one `u64` slot.
//!
//! At the C ABI (`tests/fixtures/c_abi/`):
//!
//! - **Arguments cross intact** at every arity, including across the
//!   register/stack boundary. A `u64` slot carries an `int`, a `long`, a
//!   pointer or a `char *` because the callee reads the low bits it wants
//!   (with stack slots packed per parameter width on Apple AArch64; see
//!   [`stack_image`]).
//! - **Narrow returns do not.** A 32-bit C return leaves the upper half of the
//!   register unspecified; on x86-64 it zero-extends, so `-1` read back as a
//!   `u64` is 4294967295. Every integer return is therefore truncated to its
//!   **declared** width and re-extended by [`narrow_return`].
//!
//! The trampolines cover arity `0..=32` (`c_signature::MAX_C_ARITY`,
//! DESIGN_DECISIONS.md § @C106), and both backends enforce that same ceiling
//! so any `#c` binding that compiles on `--native` can also run in the
//! interpreter. Beyond 32 C slots the binding is refused rather than truncated,
//! because calling through the wrong arity has no runtime failure signal.

#![cfg(feature = "native-extensions")]

pub use crate::c_signature::library_symbol_table;
// The declared C-library tables and symbol resolution live in `c_libs` (core); these are
// the paths generated `--native` binaries and the interpreter name.
pub use crate::c_libs::{
    library_available, library_available_native, missing_symbol_message, register_native, resolve,
    resolve_native, set_declared_libraries, set_library_symbols,
};
use crate::c_signature::{CSignature, CType};

/// ONE rung of the ladder: transmute `f` to the arity the index list names and
/// call it.
///
/// The rung's function TYPE is derived from the same index list that supplies
/// the arguments — `rung!(@ty $i)` maps each index to one `u64` — so the arity
/// is written once per rung and the transmute target cannot disagree with the
/// argument list.
macro_rules! rung {
    (@ty $i:literal) => { u64 };
    ($ret:ty, $f:expr, $args:expr; $($i:literal),* $(,)?) => {{
        let g: extern "C" fn($(rung!(@ty $i)),*) -> $ret =
            unsafe { std::mem::transmute($f) };
        g($($args[$i]),*)
    }};
}

/// The arity ladder, written ONCE and expanded per RETURN class.
///
/// A sibling of [`rung`] rather than a macro nested inside it: the arity list
/// is the part that must not drift between the three callers, so it is spelled
/// once here and the return type is what varies.  See [`call_at_arity`] for why
/// arity is the only ARGUMENT dimension.
macro_rules! call_ladder {
    ($ret:ty, $f:expr, $args:expr) => {{
        let (f, args) = ($f, $args);
        Some(match args.len() {
            0 => {
                let g: extern "C" fn() -> $ret = unsafe { std::mem::transmute(f) };
                g()
            }
            1 => rung!($ret, f, args; 0),
            2 => rung!($ret, f, args; 0, 1),
            3 => rung!($ret, f, args; 0, 1, 2),
            4 => rung!($ret, f, args; 0, 1, 2, 3),
            5 => rung!($ret, f, args; 0, 1, 2, 3, 4),
            6 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5),
            7 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6),
            8 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7),
            9 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8),
            10 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9),
            11 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10),
            12 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11),
            13 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12),
            14 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13),
            15 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14),
            16 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15),
            17 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16),
            18 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17),
            19 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18),
            20 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19),
            21 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20),
            22 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21),
            23 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22),
            24 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23),
            25 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24),
            26 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25),
            27 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26),
            28 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27),
            29 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28),
            30 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29),
            31 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30),
            32 => rung!($ret, f, args; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31),
            _ => return None,
        })
    }};
}

/// Call `f` with `args`, at the arity `args.len()` names. `None` when the arity
/// is past the ladder.
///
/// One transmute target per rung: every integer-class C type — `int`, `long`, a
/// pointer, `char *`, an enum — occupies one `u64`, so arity is the only
/// dimension. Thirty-three function types, no combinatorial explosion, and no
/// libffi.
///
/// Rungs 6 and 7 straddle the SysV x86-64 boundary — the first six integer
/// arguments travel in registers and the seventh onward on the stack — so those
/// two are the ones a hand-written trampoline is most likely to get wrong, and
/// the fixture pins both. Every rung above 7 is the same stack-passing shape as
/// 7, which is why extending the ladder is mechanical rather than a new risk
/// per rung.
///
/// The ceiling is [`MAX_C_ARITY`] and it is a **contract** number, not a
/// property of this caller: `--native` hands the signature to rustc and could
/// emit any arity, so both backends enforce the same limit.
///
/// # Safety
/// `f` must be a C function whose parameters are all integer-class and whose
/// arity equals `args.len()`. Nothing checks this at runtime — the probe called
/// an arity-1 symbol through an arity-3 trampoline and got the RIGHT answer, so
/// there is no runtime signal to check against. The declaration is the only
/// authority, which is why it is checked when it is parsed.
unsafe fn call_at_arity(f: *const (), args: &[u64]) -> Option<u64> {
    call_ladder!(u64, f, args)
}

/// The same ladder, transmuted to return a `double`.
///
/// Float arguments would require a rung per subset of float parameter positions
/// (`2^arity` register-file combinations), whereas a float return is a single
/// axis (`xmm0` vs integer return register) and costs one expansion of the
/// arity list with all integer-class arguments — matching Fortran/BLAS/LAPACK
/// functions (`ddot_`, `dnrm2_`, `dasum_`, `dlange_`, `dlamch_`) that pass
/// inputs by reference and return a scalar `double`.
///
/// # Safety
/// As [`call_at_arity`], and `f` must return a C `double`.
unsafe fn call_at_arity_f64(f: *const (), args: &[u64]) -> Option<f64> {
    call_ladder!(f64, f, args)
}

/// The `float` twin of [`call_at_arity_f64`] — `snrm2_`, `sdot_`, `sasum_`.
///
/// A separate rung set rather than a `f64` call narrowed afterwards: a C
/// `float` return leaves `xmm0` holding a single, and reading those bits as a
/// double is a denormal, not the number.
///
/// # Safety
/// As [`call_at_arity`], and `f` must return a C `float`.
unsafe fn call_at_arity_f32(f: *const (), args: &[u64]) -> Option<f32> {
    call_ladder!(f32, f, args)
}

/// Bring a raw return register back to a loft `integer`.
///
/// The register holds whatever the callee left there, and for a return narrower
/// than 64 bits the upper half is **not defined by the ABI** — x86-64 happens to
/// zero-extend, which turns a negative `int` into a large positive rather than
/// into anything that looks wrong. Truncating to the declared width and
/// re-extending by the declared signedness is the fix, and it only exists
/// because the declaration says what the width is.
#[must_use]
pub fn narrow_return(raw: u64, ret: &CType) -> i64 {
    match *ret {
        CType::Int {
            bits: 8,
            signed: true,
        } => i64::from(raw as u8 as i8),
        CType::Int {
            bits: 8,
            signed: false,
        } => i64::from(raw as u8),
        CType::Int {
            bits: 16,
            signed: true,
        } => i64::from(raw as u16 as i16),
        CType::Int {
            bits: 16,
            signed: false,
        } => i64::from(raw as u16),
        CType::Int {
            bits: 32,
            signed: true,
        } => i64::from(raw as u32 as i32),
        CType::Int {
            bits: 32,
            signed: false,
        } => i64::from(raw as u32),
        // 64-bit, and every pointer: the whole register is the value.
        _ => raw as i64,
    }
}

/// Everything the interpreter needs to make one `#c` call, resolved once at
/// wiring time rather than per call.
#[derive(Clone)]
pub struct CBinding {
    pub sig: CSignature,
    /// The loft parameter types, in declaration order — what decides how each
    /// argument is popped off the stack. Kept beside the C signature rather
    /// than re-derived, because the two together are the mapping and either
    /// alone is half of it.
    pub loft_params: Vec<crate::data::Type>,
    /// How each of those parameters is realised in C slots, from
    /// [`crate::c_signature::plan`] — the one place that answer is derived, so
    /// this caller and the `--native` emission cannot disagree about whether a
    /// vector carries a count.
    pub arg_plan: Vec<crate::c_signature::CArg>,
    pub void_return: bool,
    /// A `char *` return bound to loft `text`, which comes back through the
    /// destination record rather than the value stack.
    pub text_return: bool,
}

/// Wire every `#c` declaration into the interpreter's static-call table.
///
/// The call site needs no change: a body-less definition with no `#native`
/// symbol already resolves through `library_names` under its OWN name
/// (`state/codegen.rs`, the `lib_lookup` fallback), so registering under that
/// name is what routes the call here.
pub fn register(state: &mut crate::state::State, data: &crate::data::Data) {
    let target = crate::c_signature::CTarget::host();
    // Open required libraries declared by the program BEFORE any symbol is
    // looked up: `resolve` searches loaded libraries first, so a declared
    // library has to be loaded by the time a call happens. A failure is left
    // for the call site to report, where the binding that needed it can be
    // named.
    // An OPTIONAL library is deliberately not opened here. It is opened by
    // `resolve`'s miss path when a symbol that needs it is first looked up, so
    // a program that never calls into it runs on a machine where it is not
    // installed.
    for lib in data.c_libraries.iter().filter(|c| !c.optional) {
        crate::c_libs::load_c_library(&lib.name, &lib.pkg_dir);
    }
    // The miss path and the availability query both work off the WHOLE list:
    // re-opening an already-open required library is a no-op, and the query has
    // to be able to answer about any declared library, not only optional ones.
    set_declared_libraries(data.c_libraries.clone());
    set_library_symbols(library_symbol_table(data));
    // Bindings belong to the program: one slot per library index in its wired
    // natives (`Stores::wired`), read by [`dispatch`] without a lock.
    let mut table = Vec::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if def.c_sig.is_empty() || *def_body.code() != crate::data::Value::Null {
            continue;
        }
        let Some(Ok(sig)) = crate::c_signature::of(data, d_nr, target) else {
            continue; // reported at the declaration
        };
        let loft_params: Vec<crate::data::Type> = def
            .attributes()
            .iter()
            .filter(|a| !a.label().starts_with("__") && !a.name.starts_with('#'))
            .map(|a| a.typedef.clone())
            .collect();
        // A declaration whose shapes do not fit was already reported at the
        // declaration; skipping it here leaves the call site to report the
        // missing binding rather than marshalling against a guess.
        let Ok(arg_plan) = crate::c_signature::plan(&loft_params, &sig) else {
            continue;
        };
        let binding = CBinding {
            sig,
            loft_params,
            arg_plan,
            void_return: matches!(def.returned(), crate::data::Type::Void),
            text_return: crate::state::codegen::is_c_text_call(def),
        };
        state.static_fn(def.name(), dispatch);
        if let Some(&idx) = state.library_names.get(def.name()) {
            crate::extensions::put_slot(&mut table, idx, std::sync::Arc::new(binding));
        }
    }
    crate::extensions::wired_mut(&mut state.database).c_bindings = table;
}

/// A scalar `#c` argument popped at its loft type's own width: a boolean or a plain enum fills
/// one byte of its stack slot and a character four, and the rest of the slot is not part of the
/// value — reading eight bytes handed C a `false` as 256 (loft#2217).  The value widens to the C
/// slot the way `--native`'s `(int64_t) a` cast widens it.  Read through `.base()`, the shape
/// test every site asks (@FR-N-Shape), though a `#c` binding refuses a `τ?` parameter.
fn pop_scalar(
    stores: &mut crate::database::Stores,
    stack: &mut crate::keys::DbRef,
    loft: &crate::data::Type,
) -> u64 {
    match loft.base() {
        crate::data::Type::Boolean | crate::data::Type::Enum(_, false, _) => {
            u64::from(stores.get::<u8>(stack))
        }
        crate::data::Type::Character => u64::from(stores.get::<u32>(stack)),
        _ => stores.get::<i64>(stack) as u64,
    }
}

/// Make one `#c` call: pop the loft arguments, marshal them into `u64` slots,
/// call through the trampoline, bring the return back at its declared width.
///
/// Arguments pop in REVERSE declaration order (the stack is LIFO), which is why
/// the slots are built backwards and reversed — the same shape every native
/// handler in `native.rs` uses.
fn dispatch(stores: &mut crate::database::Stores, stack: &mut crate::keys::DbRef) {
    use crate::c_signature::CArg;
    use crate::keys::{DbRef, Str};

    let idx = stores.lib_idx;
    let Some(binding) = crate::extensions::wired(stores)
        .c_bindings
        .get(usize::from(idx))
        .cloned()
        .flatten()
    else {
        panic!("no `#c` binding registered for library index {idx}")
    };

    // The NUL-terminated copies a C string argument needs. Held here so they
    // outlive the call: loft text is UTF-8 plus a LENGTH, and C reads to the
    // first NUL, so the copy is what makes the two the same thing.
    let mut owned: Vec<Vec<u8>> = Vec::new();
    let mut slots: Vec<u64> = Vec::with_capacity(binding.sig.params.len());
    for (arg, loft) in binding
        .arg_plan
        .iter()
        .zip(binding.loft_params.iter())
        .rev()
    {
        match arg {
            CArg::TextPointer => {
                let s = stores.get::<Str>(stack);
                let bytes = s.str().as_bytes();
                let mut b = Vec::with_capacity(bytes.len() + 1);
                b.extend_from_slice(bytes);
                b.push(0u8);
                slots.push(b.as_ptr() as u64);
                owned.push(b);
            }
            CArg::VectorPtr | CArg::VectorPtrCount => {
                // A loft vector is an OUTER record whose word at (rec, pos)
                // names the data record; the elements start at byte 8 and the
                // count sits at byte 4. Pushed as count-then-pointer because
                // the slots are reversed below.
                let r = stores.get::<DbRef>(stack);
                let data_rec = if r.rec == 0 || r.pos == 0 {
                    0
                } else {
                    stores.store(&r).get_u32_raw(r.rec, r.pos)
                };
                let (ptr, count) = if data_rec == 0 {
                    (0u64, 0u64)
                } else {
                    let st = stores.store(&r);
                    let count = u64::from(st.get_u32_raw(data_rec, 4));
                    // Valid for the duration of the call only — the arena may
                    // move on the next claim, which is the contract the
                    // declaration's mapping states.
                    let p = std::ptr::from_ref(st.addr::<u8>(data_rec, 8)) as u64;
                    (p, count)
                };
                // Push the count only where the C signature has a parameter for
                // it. A Fortran routine takes each argument as a bare pointer,
                // so pushing a count there would land it where the callee
                // expects the NEXT pointer.
                if *arg == CArg::VectorPtrCount {
                    slots.push(count);
                }
                slots.push(ptr);
            }
            CArg::Scalar => slots.push(pop_scalar(stores, stack, loft)),
        }
    }
    slots.reverse();
    let slots = stack_image(slots, &binding.sig.params);

    let Some(f) = resolve(&binding.sig.symbol) else {
        panic!("{}", missing_symbol_message(&binding.sig.symbol));
    };
    // A float return goes down its own rung, because the value is in `xmm0`
    // and no amount of casting an integer register reaches it. Taken ahead of
    // the integer path so the arity failure below is reported once, in the same
    // words, whichever class the return is.
    if let CType::Float { bits } = binding.sig.ret {
        let ok = if bits == 32 {
            (unsafe { call_at_arity_f32(f, &slots) }).map(|v| stores.put(stack, v))
        } else {
            (unsafe { call_at_arity_f64(f, &slots) }).map(|v| stores.put(stack, v))
        };
        assert!(
            ok.is_some(),
            "{}",
            over_arity_message(&binding, slots.len())
        );
        return;
    }
    let Some(raw) = (unsafe { call_at_arity(f, &slots) }) else {
        panic!("{}", over_arity_message(&binding, slots.len()));
    };

    if binding.void_return {
        return;
    }
    if binding.text_return {
        // The dest was stashed by `n_set_bridge_dest`, which the call site emits
        // immediately ahead of this call (`gen_cdylib_text_dest_call`). Write into
        // it and push nothing — the codegen's stack accounting expects that,
        // matching the cdylib bridge contract.
        let Some(dest) = stores.bridge_text_dest.take() else {
            panic!(
                "`#c` text binding '{}' was called with no destination — a text return \
                 reaches C only through `gen_cdylib_text_dest_call`",
                binding.sig.symbol
            );
        };
        let s = c_text(raw);
        crate::text_null::put(
            stores
                .store_mut(&dest)
                .addr_mut::<String>(dest.rec, dest.pos),
            &s,
        );
        return;
    }
    // The declared width is what makes this right; read raw, a negative `int`
    // would arrive as a large positive.
    stores.put(stack, narrow_return(raw, &binding.sig.ret));
}

/// The argument slots as the callee reads them.
///
/// A trampoline passes every argument as one `u64`: the first eight in registers, the rest in
/// 8-byte stack slots.  That IS the C convention where a stack argument takes a whole slot
/// (x86-64, AArch64 Linux).  Apple's AArch64 convention packs stack arguments at their own
/// size and alignment instead, so a ninth `int32_t` and a tenth share one 8-byte word: called
/// through 8-byte slots, the callee read the tenth argument from the upper half of the ninth's
/// slot and every later one from the wrong place — `tiles`' `tl_draw_ground` (fourteen
/// arguments) drew another picture under the interpreter than compiled, with nothing said.
///
/// So the stack arguments are laid out here as the callee expects them and handed on as the
/// words of that image, which the trampoline's contiguous 8-byte slots reproduce byte for byte.
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
fn stack_image(slots: Vec<u64>, params: &[CType]) -> Vec<u64> {
    const IN_REGISTERS: usize = 8;
    if slots.len() <= IN_REGISTERS || slots.len() != params.len() {
        return slots;
    }
    let mut image: Vec<u8> = Vec::new();
    for (value, param) in slots[IN_REGISTERS..].iter().zip(&params[IN_REGISTERS..]) {
        let size = match param {
            CType::Int { bits, .. } => usize::from(*bits / 8).clamp(1, 8),
            _ => 8,
        };
        while !image.len().is_multiple_of(size) {
            image.push(0);
        }
        image.extend_from_slice(&value.to_le_bytes()[..size]);
    }
    while !image.len().is_multiple_of(8) {
        image.push(0);
    }
    let mut out = slots[..IN_REGISTERS].to_vec();
    for word in image.as_chunks::<8>().0 {
        out.push(u64::from_le_bytes(*word));
    }
    out
}

#[cfg(not(all(target_vendor = "apple", target_arch = "aarch64")))]
fn stack_image(slots: Vec<u64>, _params: &[CType]) -> Vec<u64> {
    slots
}

/// The message for a call past the ladder, worded once.
///
/// Every return class ends here on the same failure, and a caller who hit the
/// ceiling should not be told a different story depending on whether the symbol
/// answers an integer or a double.
fn over_arity_message(binding: &CBinding, slots: usize) -> String {
    format!(
        "`#c` symbol '{}' needs {slots} arguments; the caller covers 0..={}. Wrap it \
         in an ANSI-C shim with fewer parameters",
        binding.sig.symbol,
        crate::c_signature::MAX_C_ARITY
    )
}

/// Bring a C `char *` return back as loft text.
///
/// Three decisions, shared with `--native` (`output_c_direct_call`) so both
/// backends produce identical `text` values:
///
/// - **NULL is loft null** (`text_null::null_string`), so `??` / `!` / `match` read it as
///   null.
/// - **The bytes end at the first NUL**, because that is what `char *` means. A
///   loft text carries a length and can hold an interior NUL; a C string cannot,
///   so the crossing truncates there rather than inventing a length.
/// - **Invalid UTF-8 is replaced, not refused** — loft text is UTF-8, and a
///   locale-encoded byte from C must not take the program down (@C80).
///
/// The pointer is COPIED and never freed. See the return check in
/// `c_signature::check` for why borrowed is the only safe default.
#[must_use]
fn c_text(raw: u64) -> String {
    if raw == 0 {
        return crate::text_null::null_string();
    }
    let p = raw as *const std::ffi::c_char;
    // SAFETY: the declaration says this symbol returns `char *`, and that
    // declaration is the sole authority (with no runtime signal to check it
    // against). A non-NUL pointer from a correctly declared symbol points at a
    // NUL-terminated string.
    let bytes = unsafe { std::ffi::CStr::from_ptr(p) }.to_bytes();
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe's central finding, as a unit: a 32-bit C return read raw is a
    /// plausible large POSITIVE, and only the declared width recovers it.
    #[test]
    fn a_narrow_return_is_recovered_by_its_declared_width() {
        // What the register actually holds after `int f() { return -1; }` on
        // x86-64: the low half is 0xFFFFFFFF, the upper half zero-extended.
        let raw = 0x0000_0000_FFFF_FFFF_u64;
        assert_eq!(
            raw as i64, 4_294_967_295,
            "read raw, it is a large positive"
        );
        assert_eq!(
            narrow_return(
                raw,
                &CType::Int {
                    bits: 32,
                    signed: true
                }
            ),
            -1,
            "read at its declared width, it is -1"
        );
        assert_eq!(
            narrow_return(
                raw,
                &CType::Int {
                    bits: 32,
                    signed: false
                }
            ),
            4_294_967_295,
            "and an unsigned declaration means the large positive was right"
        );
    }

    #[test]
    fn every_narrow_width_round_trips_its_sign() {
        for (bits, neg) in [(8u8, -5i64), (16, -300), (32, -70000)] {
            let signed = CType::Int { bits, signed: true };
            let raw = neg as u64;
            assert_eq!(narrow_return(raw, &signed), neg, "{bits}-bit signed");
        }
        assert_eq!(
            narrow_return(
                u64::MAX,
                &CType::Int {
                    bits: 64,
                    signed: true
                }
            ),
            -1
        );
    }

    /// libc is linked into this test binary, so resolution is checkable with
    /// nothing installed — and a symbol that does not exist must answer None
    /// rather than a stale or null pointer.
    #[test]
    fn resolves_a_process_symbol_and_refuses_a_missing_one() {
        assert!(resolve("strlen").is_some(), "libc is in the process");
        assert!(resolve("loft_definitely_not_a_symbol_9z").is_none());
    }

    /// The trampolines, exercised against libc directly — the same thing the
    /// interpreter will do, without the interpreter in the way.
    #[test]
    fn the_trampolines_call_libc() {
        let strlen = resolve("strlen").expect("strlen");
        let s = c"hello";
        let n = unsafe { call_at_arity(strlen, &[s.as_ptr() as u64]) }.expect("arity 1");
        assert_eq!(n, 5);

        let atoi = resolve("atoi").expect("atoi");
        let neg = c"-1";
        let raw = unsafe { call_at_arity(atoi, &[neg.as_ptr() as u64]) }.expect("arity 1");
        assert_eq!(
            narrow_return(
                raw,
                &CType::Int {
                    bits: 32,
                    signed: true
                }
            ),
            -1,
            "atoi returns a 32-bit int; raw it reads {raw}"
        );

        let abs = resolve("abs").expect("abs");
        let raw = unsafe { call_at_arity(abs, &[(-7i64) as u64]) }.expect("arity 1");
        assert_eq!(
            narrow_return(
                raw,
                &CType::Int {
                    bits: 32,
                    signed: true
                }
            ),
            7
        );
    }

    /// Beyond the ladder the answer is None, never a truncated call: a wrong
    /// arity is SILENT (the probe got the right answer from an arity-3 call to
    /// an arity-1 symbol), so nothing downstream would catch it.
    #[test]
    fn an_arity_past_the_ladder_is_refused_not_truncated() {
        let f = resolve("abs").expect("abs");
        let too_many = vec![0u64; crate::c_signature::MAX_C_ARITY + 1];
        assert!(unsafe { call_at_arity(f, &too_many) }.is_none());
        assert!(unsafe { call_at_arity(f, &[0u64; crate::c_signature::MAX_C_ARITY]) }.is_some());
    }

    /// `--native` calls an optional library's symbol by transmuting a
    /// runtime-resolved pointer to its typed `extern "C"` signature so rustc
    /// still truncates and sign-extends narrow returns at the ABI boundary
    /// (`atoi("-1") == -1`).
    ///
    /// The width-blind alternative is not asserted here, because it has no
    /// hand-computable value to assert: a C `int` return leaves the upper half
    /// of `rax` UNSPECIFIED (measured on this host: `u64::MAX`, not the
    /// zero-extended 4294967295 the interpreter's trampoline reads). That is a
    /// stronger reason to transmute to the declared signature than a wrong
    /// constant would be, and the deterministic half of the claim is
    /// `a_narrow_return_is_recovered_by_its_declared_width`, which builds the
    /// raw register value by hand.
    #[test]
    fn a_lazily_resolved_pointer_keeps_its_declared_width() {
        let p = resolve("atoi").expect("atoi is in the process");
        let typed: unsafe extern "C" fn(*const std::ffi::c_char) -> i32 =
            unsafe { std::mem::transmute::<*const (), _>(p) };
        assert_eq!(unsafe { typed(c"-1".as_ptr()) }, -1);
        assert_eq!(unsafe { typed(c"2147483647".as_ptr()) }, i32::MAX);
    }

    /// The miss path, end to end: a symbol that is in NO loaded library and NOT
    /// in the process resolves only once its library has been opened on demand.
    ///
    /// The control is what makes it a measurement rather than an agreement with
    /// itself — the same symbol is unresolvable BEFORE the optional library is
    /// declared, so a harness that always answered `Some` would fail here.
    #[test]
    fn an_optional_library_opens_on_the_miss_that_needs_it() {
        let so = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/c_abi/liblc_types.so"
        );
        if !crate::file_access::exists(so) {
            // The fixture is built by `make` in that directory; without it this
            // test has nothing to measure and must not read as a pass.
            eprintln!("SKIP: {so} not built");
            return;
        }

        set_declared_libraries(Vec::new());
        assert!(
            resolve("lc_strlen").is_none(),
            "control: the fixture's symbol is not in the process"
        );

        set_declared_libraries(vec![crate::data::CLibrary {
            name: so.to_string(),
            pkg_dir: String::new(),
            optional: true,
            shim: Vec::new(),
        }]);
        let p = resolve("lc_strlen").expect("resolved after the miss opened the library");

        let f: unsafe extern "C" fn(*const std::ffi::c_char) -> i64 =
            unsafe { std::mem::transmute::<*const (), _>(p) };
        assert_eq!(
            unsafe { f(c"hello".as_ptr()) },
            5,
            "and the call through it is right"
        );
    }
}
