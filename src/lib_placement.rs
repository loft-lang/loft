// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I116 — Library placement — in-process, a worker, or another machine

//! Where a library RUNS, declared as deployment policy rather than written into
//! the source that calls it.
//!
//! A library marks itself `[library] placement = "process"` in its `loft.toml`
//! and its consumers keep calling the same typed `pub fn` surface they already
//! use. The call travels over a shared memory-mapped file to a worker process
//! that holds the library, and comes back as an ordinary loft value. Nothing in
//! the calling source names a process, a pipe, or a command line — which is the
//! whole point, and also the invariant the parity gate checks:
//!
//! > A call to a library is indistinguishable — in type, effect,
//! > ownership/lifetime, and error behaviour — from the same call in-process.
//!
//! # Why the handshake spins before it sleeps
//!
//! The obvious wire is "write the request, `FUTEX_WAKE` the worker, sleep until
//! it answers". Measured, that costs ~4 µs a call — 77× a native in-process
//! call and 246× an interpreted one. At that price placement is *not* policy,
//! because moving a library would change the shape of the code calling it:
//! callers would have to batch.
//!
//! So each side spins briefly before sleeping, and — the load-bearing half —
//! publishes a **sleeper count** so the other side pays the `FUTEX_WAKE`
//! syscall only when someone is genuinely asleep. Back-to-back calls then never
//! reach a syscall at all (~130 ns, 2.4× a native in-process call) while an idle
//! worker still gives its core back. The naive version is a performance bug,
//! not a simpler variant of this one.
//!
//! # What crosses the boundary
//!
//! Scalars and small text cross inline in the wire frame via [`crate::host::Value`],
//! so the boundary shares one scalar vocabulary with the host call API. Structs,
//! vectors, and oversized text cross as records in the shared [`arena`] stores
//! rather than being re-encoded into a second wire format. A signature outside
//! what [`dispatch`] can route (such as an unpromoted text return or a `View`
//! compound return) is left unmarked at load time and runs in-process; it never
//! becomes a call that fails later.
//!
//! # Platform
//!
//! The declaration is portable — every platform parses `placement` and every
//! platform agrees on what it means. The *transport* runs on every Unix: the
//! handshake's wait is a futex on Linux, the shared wait-on-address on macOS, and a
//! short poll elsewhere (`wire::futex_wait`). On Windows a process-placed library
//! runs in-process, which by the invariant above is the same program; set
//! `LOFT_REQUIRE_PLACEMENT=1` to make the lost isolation an error instead.

pub use crate::manifest::Placement;

/// The call arena — the shared store a struct or a vector crosses in, rather
/// than being re-encoded into a second wire vocabulary.
// approved exemption: placement on Windows (a shared-memory mapping and a parent-death watch) is future work outside @PLN184; a placed library runs in-process there
#[cfg(unix)]
pub mod arena;

/// The transport: the shared mapping, the spin-then-sleep handshake, the frame
/// codec, and the two ends of a call.  Unix only — the mapping is `mmap`; see the
/// Platform note above.
// approved exemption: placement on Windows (a shared-memory mapping and a parent-death watch) is future work outside @PLN184; a placed library runs in-process there
#[cfg(unix)]
pub mod wire;

/// Routing a placed library's calls from the interpreter into its worker —
/// what makes the declaration take effect on an ordinary `use`.
// approved exemption: placement on Windows (a shared-memory mapping and a parent-death watch) is future work outside @PLN184; a placed library runs in-process there
#[cfg(unix)]
pub mod dispatch;

// approved exemption: placement on Windows (a shared-memory mapping and a parent-death watch) is future work outside @PLN184; a placed library runs in-process there
#[cfg(unix)]
pub use wire::{Wire, Worker, serve, serve_remote};
