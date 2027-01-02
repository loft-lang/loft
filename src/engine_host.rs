// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I85 — Engine-host kernel natives

//! Engine-host kernel natives: the Rust mechanics behind
//! the kernel's loft library (`lib/engine_host`).  The host-boundary principle
//! ([`plans/18-engine-host/ENGINE_HOST.md`]): this module owns **mechanics** —
//! the socket pump (non-blocking peek before read),
//! the event queue, drift-free tick scheduling, send/broadcast — and *no game
//! meaning*.  The loft side owns meaning: `run(port, tick_us, on_event, on_tick)`
//! loops over these natives and invokes the user's closures via ordinary fn-ref
//! calls (no Rust→closure callback machinery is needed).
//!
//! Scope: the **events class** (WS text frames, queue-to-empty),
//! plus the **state-sync class over UDP** — the quick channel beside
//! the websockets.  Events and bulk STAY on WS (reliable+ordered for free); the
//! UDP side carries ONLY latest-value state, so it needs no retransmit,
//! fragmentation, or congestion machinery:
//!
//! - One UDP socket on the SAME port number as the TCP listener (zero config).
//! - Identity = a per-connection **session key**: at the WebSocket upgrade the
//!   kernel draws 32 random bytes from the OS and hands them over with the cid
//!   in the 101 response (`X-Loft-UDP: <cid>:<64 hex digits>` — issuance and
//!   transport both kernel-internal).  Every datagram, both ways, is sealed
//!   under it ([`seal`]: kind, cid, seq, payload and a 16-byte HMAC-SHA256
//!   tag); one that does not open, or whose seq was taken already, changes no
//!   slot, path or keepalive.  The client's sealed hello binds its source addr
//!   and is acked with a sealed `A`; from then on the source address is a
//!   routing hint — the newest authenticated datagram moves the path (NAT
//!   rebinding).  The seal protects the seat and the samples' integrity, not
//!   their confidentiality, and it is as strong as the channel that carried the
//!   key: under `ws://` the key crosses the network in plain text, so such a
//!   session is LAN-grade.  The C runtime (`loft_engine.h`) speaks the same
//!   datagram; the two interoperate.
//! - Inbound sync datagrams **conflate to newest per sender** (a higher
//!   authenticated seq overwrites the slot; stale/reordered seqs are discarded
//!   — never apply an old pose).  The loft side drains the dirty slots at tick
//!   time via `n_kernel_sync_next` — late-latch by construction.
//! - Outbound `n_kernel_sync_send` stamps a per-cid seq and sends a datagram
//!   when the client has a live UDP path, else falls back to a WS frame —
//!   phones stay `wss`, native peers ride UDP, same world.
//! - Any authenticated datagram refreshes the path's keepalive; a silent path
//!   unbinds after [`UDP_TIMEOUT_US`] and sends fall back to WS (the client
//!   keeps a steady keepalive cadence — which doubles as the phone radio wake).
//! - Datagrams are capped at [`UDP_MAX_DATAGRAM`] bytes, seal included
//!   (overlay-shaved MTUs fragment silently above ~1200): oversized sync sends
//!   are dropped with a once-per-kernel warning, never a halt.
//!
//! Wire: WebSocket text frames (`<msg_id>:<payload>` convention is the loft
//! side's concern — the kernel passes payloads through verbatim).

// VecDeque / keys::Str are used only in the native (non-wasm) engine-host
// paths, so they read as unused in wasm / feature-restricted builds.
#[allow(unused_imports)]
use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{ErrorKind, Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

use crate::database::Stores;
#[allow(unused_imports)]
use crate::keys::{DbRef, Str};

/// One pumped event: connect (0), message (1), disconnect (2).
#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
struct Event {
    cid: i64,
    kind: i64,
    payload: String,
    /// HTTP completion status for kind-3 events (negative = transport
    /// error / timeout; -2 = http support not compiled in); 0 otherwise.
    status: i64,
}

// ── Non-blocking outbound HTTP (the events-class integration) ─────────────
//
// The one invariant: `http_fetch` returns BEFORE any network I/O happens,
// and the completion is delivered through the SAME queue / drain / budget
// as every other event — a slow or stalled request can never stall the
// loop.  The kernel is the program's (`Stores::engine`), which a request
// thread cannot reach, so the request threads park completions in this
// global queue; each pump turn drains it into the host's event queue as
// ordinary kind-3 events (cid = the request id).

#[cfg(not(target_arch = "wasm32"))]
static HTTP_NEXT_ID: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
#[cfg(not(target_arch = "wasm32"))]
static HTTP_DONE: std::sync::Mutex<Vec<HttpDone>> = std::sync::Mutex::new(Vec::new());

#[cfg(not(target_arch = "wasm32"))]
struct HttpDone {
    id: i64,
    status: i64,
    body: String,
}

#[cfg(not(target_arch = "wasm32"))]
/// Outbound requests time out here (no knob — the F-principle: the engine
/// takes the correct path unasked; a stalled socket must not leak workers
/// forever).  Generous enough for Overpass-style upstreams (`timeout:25`).
#[cfg(feature = "registry")]
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(not(target_arch = "wasm32"))]
/// Move every finished request into the host's event queue.  Called at the
/// top of BOTH pumps (server kernel + client/windowed), so whichever host
/// this process runs sees its completions as ordinary events.
fn drain_http_done(events: &mut VecDeque<Event>) {
    let mut done = HTTP_DONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for d in done.drain(..) {
        events.push_back(Event {
            cid: d.id,
            kind: 3,
            payload: d.body,
            status: d.status,
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// `http_fetch(method, url, body, headers) -> integer` — begin a
/// non-blocking outbound HTTP request; returns the request id immediately.
/// The completion arrives as a kind-3 event: cid = this id, status = the
/// HTTP status (negative on transport error / timeout), payload = the
/// response body.  `headers` is newline-separated `Name: value` lines;
/// an empty `body` sends a bodyless request.
pub fn n_kernel_http_fetch(stores: &mut Stores, stack: &mut DbRef) {
    let headers = stores.get::<Str>(stack).str().to_owned();
    let body = stores.get::<Str>(stack).str().to_owned();
    let url = stores.get::<Str>(stack).str().to_owned();
    let method = stores.get::<Str>(stack).str().to_owned();
    let id = http_fetch_impl(method, url, body, headers);
    stores.put(stack, id);
}

#[cfg(not(target_arch = "wasm32"))]
/// The fetch body shared by both calling conventions (see `listen_impl`).
// Args are owned so the `registry` branch can `move` them into the worker
// thread; without `registry` they are only borrowed for a no-op, so silence
// the by-value lint in that build rather than break the move path.
#[cfg_attr(
    not(feature = "registry"),
    allow(clippy::needless_pass_by_value, unused_variables)
)]
fn http_fetch_impl(method: String, url: String, body: String, headers: String) -> i64 {
    let id = HTTP_NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "registry")]
    std::thread::spawn(move || {
        let agent = crate::tls::agent_builder().timeout(HTTP_TIMEOUT).build();
        let mut req = agent.request(&method, &url);
        for line in headers.lines() {
            if let Some((name, value)) = line.split_once(':') {
                req = req.set(name.trim(), value.trim());
            }
        }
        let result = if body.is_empty() {
            req.call()
        } else {
            req.send_string(&body)
        };
        let (status, text) = match result {
            Ok(resp) => (
                i64::from(resp.status()),
                resp.into_string().unwrap_or_default(),
            ),
            // Non-2xx is a COMPLETION, not a transport error — the handler
            // decides what a 404 means.
            Err(ureq::Error::Status(code, resp)) => {
                (i64::from(code), resp.into_string().unwrap_or_default())
            }
            Err(e) => (-1, e.to_string()),
        };
        HTTP_DONE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(HttpDone {
                id,
                status,
                body: text,
            });
    });
    #[cfg(not(feature = "registry"))]
    {
        let _ = (&headers, &body, &url, &method);
        HTTP_DONE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(HttpDone {
                id,
                status: -2,
                body: "http support not compiled in (registry feature)".to_string(),
            });
    }
    id
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_event_status() -> integer` — the status of the last-popped event.
pub fn n_kernel_event_status(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_kernel(&mut stores.engine, |k| k.last.status).unwrap_or(0);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// A silent UDP path unbinds after this long; the client's keepalive cadence
/// (~500 ms — also the phone radio wake) keeps a live path far inside it.
const UDP_TIMEOUT_US: i64 = 3_000_000;
#[cfg(not(target_arch = "wasm32"))]
/// The whole datagram's cap, seal included (`seal::OVERHEAD` bytes, so a payload gets
/// 1171) — overlay/VPN-shaved MTUs fragment silently above ~1200 bytes, and a fragmented
/// "fast path" is slower than the WS one.
const UDP_MAX_DATAGRAM: usize = 1200;

// ── The state-sync datagram's seal (both roles; the C twin is `loft_engine.h`) ──────────────
//
// A connection's UDP path is keyed by a random 32-byte session key the listener draws at the
// WebSocket upgrade and hands over in the 101 response (`X-Loft-UDP: <cid>:<64 hex digits>`).
// Every datagram, both ways:
//
//   kind (1 byte) | cid (4 bytes, big-endian) | seq (8 bytes, big-endian) | payload | tag (16 bytes)
//
// `tag` is the first 16 bytes of HMAC-SHA256 under the session key over the direction byte
// (`c` toward the listener, `s` toward the client — a datagram reflected back at its sender
// does not verify) followed by everything before the tag.  HMAC-SHA256 rather than Poly1305:
// both twins already carry SHA-256 (`sha2` here, `loft_sha256` in the C runtime), and Poly1305
// needs a fresh one-time key per message, which means a stream cipher beside it.
//
// A receiver checks the tag before anything else, then the seq against a 64-wide replay window
// (`Replay`); a datagram that fails either changes nothing.  Only the newest authenticated seq
// moves the path to the datagram's source address (NAT rebinding), and the same seq is the
// one a sync sample conflates with, so a forged or replayed seq can never make a genuine
// sample stale.
#[cfg(not(target_arch = "wasm32"))]
mod seal {
    use sha2::{Digest, Sha256};

    pub(super) const KEY_BYTES: usize = 32;
    pub(super) type Key = [u8; KEY_BYTES];
    const HEAD: usize = 13;
    const TAG: usize = 16;
    /// The bytes a sealed datagram adds to its payload.
    pub(super) const OVERHEAD: usize = HEAD + TAG;
    /// The direction byte of a datagram toward the listener / toward the client.
    pub(super) const TO_LISTENER: u8 = b'c';
    pub(super) const TO_CLIENT: u8 = b's';

    /// HMAC-SHA256 (RFC 2104) of the concatenated `parts` under a key of at most 64 bytes.
    pub(super) fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
        debug_assert!(key.len() <= 64);
        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for (i, k) in key.iter().enumerate() {
            ipad[i] ^= k;
            opad[i] ^= k;
        }
        let mut inner = Sha256::new();
        inner.update(ipad);
        for p in parts {
            inner.update(p);
        }
        let mut outer = Sha256::new();
        outer.update(opad);
        outer.update(inner.finalize());
        outer.finalize().into()
    }

    fn tag(key: &Key, dir: u8, body: &[u8]) -> [u8; TAG] {
        let mac = hmac_sha256(key, &[&[dir], body]);
        let mut t = [0u8; TAG];
        t.copy_from_slice(&mac[..TAG]);
        t
    }

    /// A datagram of `kind` carrying `payload`, sealed under `key` for direction `dir`.
    pub(super) fn seal(
        key: &Key,
        dir: u8,
        kind: u8,
        cid: u32,
        seq: u64,
        payload: &[u8],
    ) -> Vec<u8> {
        let mut d = Vec::with_capacity(OVERHEAD + payload.len());
        d.push(kind);
        d.extend_from_slice(&cid.to_be_bytes());
        d.extend_from_slice(&seq.to_be_bytes());
        d.extend_from_slice(payload);
        let t = tag(key, dir, &d);
        d.extend_from_slice(&t);
        d
    }

    /// The connection a datagram names, read before its key is known; `None` for a runt.
    pub(super) fn cid_of(d: &[u8]) -> Option<usize> {
        if d.len() < OVERHEAD {
            return None;
        }
        Some(u32::from_be_bytes([d[1], d[2], d[3], d[4]]) as usize)
    }

    /// `(kind, seq, payload)` of a datagram whose tag verifies under `key` for direction `dir`,
    /// with a seq in `1..=i64::MAX`; `None` for anything else.
    pub(super) fn open<'a>(key: &Key, dir: u8, d: &'a [u8]) -> Option<(u8, i64, &'a [u8])> {
        if d.len() < OVERHEAD {
            return None;
        }
        let (body, got) = d.split_at(d.len() - TAG);
        let want = tag(key, dir, body);
        // Constant time: the comparison reveals nothing about how much of a forged tag held.
        if want.iter().zip(got).fold(0u8, |acc, (a, b)| acc | (a ^ b)) != 0 {
            return None;
        }
        let mut s = [0u8; 8];
        s.copy_from_slice(&body[5..HEAD]);
        let seq = i64::try_from(u64::from_be_bytes(s))
            .ok()
            .filter(|&q| q > 0)?;
        Some((body[0], seq, &body[HEAD..]))
    }

    /// The authenticated seqs a receiver has taken: the highest, and which of the 63 below it.
    #[derive(Default)]
    pub(super) struct Replay {
        hi: i64,
        seen: u64,
    }

    impl Replay {
        /// Take `seq` once: `Some(true)` when it is the newest yet, `Some(false)` when it is an
        /// older one not seen before (reordered on the way), `None` when it was seen already or
        /// is older than the window.
        pub(super) fn admit(&mut self, seq: i64) -> Option<bool> {
            if seq > self.hi {
                let shift = seq - self.hi;
                self.seen = if shift >= 64 { 0 } else { self.seen << shift };
                self.seen |= 1;
                self.hi = seq;
                return Some(true);
            }
            let back = self.hi - seq;
            if back >= 64 || self.seen & (1 << back) != 0 {
                return None;
            }
            self.seen |= 1 << back;
            Some(false)
        }
    }

    /// A session key from the operating system's random source; `None` when it gave none — the
    /// connection then gets no UDP path and everything rides the WebSocket.
    pub(super) fn fresh_key() -> Option<Key> {
        let mut k = [0u8; KEY_BYTES];
        getrandom::getrandom(&mut k).ok()?;
        Some(k)
    }

    /// The `X-Loft-UDP` value: `<cid>:<key as 64 lowercase hex digits>`.
    pub(super) fn offer(cid: usize, key: &Key) -> String {
        use std::fmt::Write as _;
        let mut s = format!("{cid}:");
        for b in key {
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// The `(cid, key)` an `X-Loft-UDP` value offers; `None` for anything malformed.
    pub(super) fn parse_offer(v: &str) -> Option<(u32, Key)> {
        let (cid, hex) = v.trim().split_once(':')?;
        if hex.len() != 2 * KEY_BYTES || !cid.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut k = [0u8; KEY_BYTES];
        for (i, b) in k.iter_mut().enumerate() {
            *b = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
        }
        Some((cid.parse().ok()?, k))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// RFC 4231 test case 1: the HMAC-SHA256 the seal is built on.
        #[test]
        fn hmac_sha256_matches_rfc_4231() {
            let mac = hmac_sha256(&[0x0b; 20], &[b"Hi ", b"There"]);
            let want = "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7";
            let want: Vec<u8> = (0..32)
                .map(|i| u8::from_str_radix(&want[2 * i..2 * i + 2], 16).unwrap())
                .collect();
            assert_eq!(mac.to_vec(), want);
        }

        // Guards the finding written up in doc/security/2026-11-engine-host-udp-datagram-auth.md.
        #[test]
        fn a_sealed_datagram_opens_only_under_its_key_and_direction() {
            let key = [7u8; KEY_BYTES];
            let d = seal(&key, TO_LISTENER, b'S', 3, 42, b"2:7,1,2");
            assert_eq!(cid_of(&d), Some(3));
            assert_eq!(
                open(&key, TO_LISTENER, &d),
                Some((b'S', 42, &b"2:7,1,2"[..]))
            );
            assert_eq!(open(&key, TO_CLIENT, &d), None, "reflected");
            assert_eq!(
                open(&[8u8; KEY_BYTES], TO_LISTENER, &d),
                None,
                "another key"
            );
            let mut flipped = d.clone();
            flipped[10] ^= 1;
            assert_eq!(open(&key, TO_LISTENER, &flipped), None, "a changed seq");
            assert_eq!(
                open(&key, TO_LISTENER, &d[..d.len() - 1]),
                None,
                "a cut tag"
            );
        }

        // Guards the finding written up in doc/security/2026-11-engine-host-udp-datagram-auth.md.
        #[test]
        fn the_replay_window_takes_each_seq_once() {
            let mut r = Replay::default();
            assert_eq!(r.admit(5), Some(true));
            assert_eq!(r.admit(5), None);
            assert_eq!(r.admit(3), Some(false));
            assert_eq!(r.admit(3), None);
            assert_eq!(r.admit(200), Some(true));
            assert_eq!(r.admit(136), None, "older than the window");
            assert_eq!(r.admit(137), Some(false));
        }

        // Guards the finding written up in doc/security/2026-11-engine-host-udp-datagram-auth.md.
        #[test]
        fn an_offer_round_trips() {
            let key: Key = std::array::from_fn(|i| (i * 7) as u8);
            assert_eq!(parse_offer(&offer(12, &key)), Some((12, key)));
            assert_eq!(
                parse_offer("0123456789abcdef"),
                None,
                "16 hex digits with no cid is no offer"
            );
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// A client's bound UDP path: where its newest authenticated datagram came from.
struct UdpPath {
    addr: SocketAddr,
    last_seen_us: i64,
}

/// One inbound conflation slot: the newest `S:` datagram from this peer for
/// one `(msg_id, key)`.  Latest-value semantics — a higher seq overwrites, a
/// stale seq is dropped.
#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
struct SyncSlot {
    /// The `msg_id` parsed from the datagram's payload (`-1` = unframed).
    msg_id: i64,
    /// For a `sync_class_keyed` kind: the payload's first field (the entity
    /// id — "2:7,…" → "7"), so N entities keep N latest-values.  "" for
    /// unkeyed kinds (one latest-value per kind).
    key: String,
    seq: i64,
    payload: String,
    dirty: bool,
}

#[cfg(not(target_arch = "wasm32"))]
/// Per-connection network state beyond the TCP stream itself; lives and dies
/// with the connection slot (a reused cid starts fresh).
struct ClientNet {
    /// The UDP session key for this WS session (`None` = no UDP listener, or no random
    /// source: everything rides WS).
    key: Option<seal::Key>,
    /// The authenticated seqs taken from this client's datagrams.
    rx: seal::Replay,
    path: Option<UdpPath>,
    /// One outbound seq space per peer for ALL sync-channel sends — datagrams
    /// AND keyframes — so the receiver's slots totally order them even when
    /// the carriers race (a keyframe on TCP vs in-flight datagrams).
    out_seq: i64,
    /// Conflation slots, one per `msg_id` this client has sent (newest per
    /// sender PER MESSAGE KIND — two sync kinds never collapse each other).
    slots: Vec<SyncSlot>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ClientNet {
    fn new(key: Option<seal::Key>) -> Self {
        ClientNet {
            key,
            rx: seal::Replay::default(),
            path: None,
            out_seq: 0,
            slots: Vec::new(),
        }
    }
}

// The wire-schema-as-data table:
// `msg_id -> keyed?` for the kinds whose messages are **latest-value state**
// (the sync class — conflate, ride UDP when the peer can).  `keyed = true`
// (`sync_class_keyed`) conflates per the payload's first field — the entity
// id — so one kind carries N entities' latest-values ("state-sync keyed by
// cid" from the class table); `false` keeps one latest-value per kind.
// Everything undeclared is the event class (must-deliver, rides WS).
// Lives outside `Kernel` so declarations may precede `run()`: in the program's engine
// context (`EngineCx::sync_ids`).
type SyncIds = std::collections::HashMap<i64, bool>;

/// A program's engine host: its declared sync classes, and natively its server
/// kernel, its client, its build swap and the world it carries (`Stores::engine`).  The
/// program's own (`@FR-C-Own`): two programs in one process serve apart.  The C runtime keeps
/// the same as its process's, one program per binary (`loft_engine.h`).
#[derive(Default)]
pub struct EngineCx {
    #[cfg(not(target_arch = "wasm32"))]
    kernel: Option<Kernel>,
    #[cfg(not(target_arch = "wasm32"))]
    client: Option<ClientKernel>,
    /// The browser's connector (`browser`): the WebSocket client of a page.
    #[cfg(all(target_arch = "wasm32", feature = "wasm"))]
    browser: Option<browser::BrowserClient>,
    pub(crate) ctl: EngineCtl,
}

/// The part of a program's engine host its kernel's pump also reaches — the sync classes a
/// frame is read by, and the swap, the world and the rebuild a control command drives — kept
/// apart from the kernel so the pump holds both.
#[derive(Default)]
pub(crate) struct EngineCtl {
    sync_ids: SyncIds,
    #[cfg(not(target_arch = "wasm32"))]
    swap: SwapPhase,
    /// `D!:swap fast`: the next swap goes into the rebuilt binary at full speed, even from an
    /// interpreted host, which otherwise swaps into the program interpreted again.
    #[cfg(not(target_arch = "wasm32"))]
    swap_fast: bool,
    /// The snapshot root registered by `swap_world`: (record, known_type).
    world_root: Option<(DbRef, u16)>,
    /// The world snapshot the page staged for this program's `swap_world` (`wasm_entry::Game`).
    #[cfg(host_fs)]
    swap_stage: Option<String>,
    /// The registered world's layout sidecar, when it goes over as an image.
    #[cfg(not(target_arch = "wasm32"))]
    world_layout: Option<String>,
    /// The background build of the next instance (`live_rebuild`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) rebuild: crate::live_rebuild::RebuildCx,
    /// The debug channel's breakpoints, subscriber and waiting commands (`live_control`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) debug: crate::live_control::DebugCx,
    /// The parked interpreter of a live build (`live_dispatch`), held without naming its type
    /// (the core layer names no interpreter type).  Out of here while a dispatch runs it, so a
    /// control command that arrives during that dispatch's pause finds none and is queued.
    pub(crate) live: Option<Box<dyn std::any::Any>>,
}

impl Clone for EngineCx {
    /// A new context (a worker's `Stores`) serves nothing.
    fn clone(&self) -> Self {
        EngineCx::default()
    }
}

/// The leading `<digits>:` of a wire message, or `-1` when unframed.
#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
fn msg_id_of(msg: &str) -> i64 {
    msg.split_once(':')
        .and_then(|(id, _)| id.parse::<i64>().ok())
        .unwrap_or(-1)
}

#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
fn is_sync_msg(sync: &SyncIds, msg: &str) -> bool {
    let id = msg_id_of(msg);
    id >= 0 && sync.contains_key(&id)
}

/// The conflation key for a payload: the first comma-field after the kind
/// for keyed kinds ("2:7,x,y" → "7"), "" for unkeyed/unframed ones.
#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
fn sync_key_of(sync: &SyncIds, payload: &str) -> String {
    let id = msg_id_of(payload);
    let keyed = id >= 0 && sync.get(&id).copied().unwrap_or(false);
    if !keyed {
        return String::new();
    }
    let body = payload.split_once(':').map_or("", |(_, b)| b);
    body.split(',').next().unwrap_or("").to_string()
}

/// Conflate one inbound `S:` payload into a slot set: per `msg_id`, a higher
/// seq overwrites, a stale/reordered seq is discarded.  Shared by both roles
/// (the listener's per-client slots and the connector's server slots) — the
/// queue machinery must never fork between them.
#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
fn find_or_create_slot<'a>(
    sync: &SyncIds,
    slots: &'a mut Vec<SyncSlot>,
    payload: &str,
) -> Option<&'a mut SyncSlot> {
    // Bounded slot count — a peer inventing endless ids/keys cannot grow
    // memory; sync is loss-tolerant by definition, so over-cap drops.
    const SYNC_SLOTS_MAX: usize = 256;
    let msg_id = msg_id_of(payload);
    let key = sync_key_of(sync, payload);
    match slots
        .iter_mut()
        .position(|s| s.msg_id == msg_id && s.key == key)
    {
        Some(i) => Some(&mut slots[i]),
        None if slots.len() >= SYNC_SLOTS_MAX => None,
        None => {
            slots.push(SyncSlot {
                msg_id,
                key,
                seq: -1,
                payload: String::new(),
                dirty: false,
            });
            slots.last_mut()
        }
    }
}

/// Ordered-carrier conflation: a sync-class message arriving over WS (a
/// phone's pose; a native client's pre-bind fallback).  The carrier is
/// ordered and lossless, so the arrival order IS the seq — continue the
/// slot's space, so a later datagram (the sender counts its sync sends
/// across BOTH carriers) still reads as newer.
#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
fn conflate_ws(sync: &SyncIds, slots: &mut Vec<SyncSlot>, payload: &str) {
    if let Some(slot) = find_or_create_slot(sync, slots, payload) {
        slot.seq += 1;
        slot.payload.clear();
        slot.payload.push_str(payload);
        slot.dirty = true;
    }
}

#[allow(dead_code)] // @PLN18 phase-05a UDP state-sync scaffolding
fn conflate_slot(sync: &SyncIds, slots: &mut Vec<SyncSlot>, seq: i64, payload: &str) {
    let Some(slot) = find_or_create_slot(sync, slots, payload) else {
        return;
    };
    if seq > slot.seq {
        slot.seq = seq;
        slot.payload.clear();
        slot.payload.push_str(payload);
        slot.dirty = true;
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct Kernel {
    listener: TcpListener,
    /// The state-sync datagram socket (same port number); `None` = bind
    /// failed at listen time (warned once; everything rides WS).
    udp: Option<UdpSocket>,
    /// Slot-indexed connections; `None` = free slot (cid = index, reused).
    conns: Vec<Option<TcpStream>>,
    /// Parallel to `conns`: session key / UDP path / conflation slot per client.
    net: Vec<ClientNet>,
    events: VecDeque<Event>,
    /// The event handed out by the last `n_kernel_next_event`.
    last: Event,
    /// The slot handed out by the last `n_kernel_sync_next`.
    last_sync: (i64, i64, String),
    start: Instant,
    tick_interval_us: i64,
    last_tick_us: i64,
    warned_oversize: bool,
    /// False once `kernel_stop()` ran — a windowed listener's exit: `run`
    /// returns at the top of its next turn (mirror of the connector's
    /// `client_stop`).
    alive: bool,
    /// Debug RELAY: a client that opted into debugging
    /// (`--debug=<name>`) registers its NAME here (conn slot → name), so an
    /// agent's `D!:@<name>:<cmd>` frame forwards to that client's socket.
    debug_names: std::collections::HashMap<usize, String>,
    /// The connections whose upgrade came from a page of another site.
    foreign_pages: std::collections::HashSet<usize>,
    /// `@C172` — the connections whose opening request named this run's debug token: only
    /// they may send agent commands.
    debug_agents: std::collections::HashSet<usize>,
    /// While a forwarded debug command is outstanding: the client
    /// conn slot → the agent conn slot that sent it, so the client's `D!:reply`
    /// routes back to the requesting agent.
    debug_relay: std::collections::HashMap<usize, usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Kernel {
    fn now_us(&self) -> i64 {
        self.start.elapsed().as_micros() as i64
    }

    /// A fresh UDP session key for a new connection, `None` without a UDP socket.
    fn fresh_key(&self) -> Option<seal::Key> {
        self.udp.as_ref()?;
        seal::fresh_key()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn with_kernel<R>(e: &mut EngineCx, f: impl FnOnce(&mut Kernel) -> R) -> Option<R> {
    e.kernel.as_mut().map(f)
}

/// [`with_kernel`] for a body that also reaches the control part ([`EngineCtl`]).
#[cfg(not(target_arch = "wasm32"))]
fn with_kernel_ctl<R>(
    e: &mut EngineCx,
    f: impl FnOnce(&mut Kernel, &mut EngineCtl) -> R,
) -> Option<R> {
    let EngineCx { kernel, ctl, .. } = e;
    kernel.as_mut().map(|k| f(k, ctl))
}

/// Hand the program the world snapshot its page staged, for its `swap_world` to restore.
#[cfg(host_fs)]
pub(crate) fn stage_swap(stores: &mut Stores, snapshot: Option<String>) {
    stores.engine.ctl.swap_stage = snapshot;
}

/// The world the program registered with `swap_world`, if any: its root and its known type.
#[cfg(host_fs)]
#[must_use]
pub(crate) fn world_root(stores: &Stores) -> Option<(DbRef, u16)> {
    stores.engine.ctl.world_root
}

/// The program's parked live interpreter, when it runs a live build (`live_dispatch`).
pub(crate) fn live(stores: &mut Stores) -> &mut Option<Box<dyn std::any::Any>> {
    &mut stores.engine.ctl.live
}

/// The program's debug channel state (`live_control::DebugCx`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn debug(stores: &mut Stores) -> &mut crate::live_control::DebugCx {
    &mut stores.engine.ctl.debug
}

// ── WS mechanics (unbuffered TcpStream reads — a BufReader would steal bytes
//    between pump turns; the frame reader peeks the header non-blocking, then
//    reads the in-flight frame with a short blocking timeout bound) ───────────

#[cfg(not(target_arch = "wasm32"))]
/// Upgrade a freshly-accepted stream: parse the HTTP request head, answer the
/// WebSocket handshake.  Returns the stream ready for frame traffic, or `None`
/// (not an upgrade / malformed — the connection is dropped), with whether the request came
/// from a page of another site (`ws_handshake::foreign_origin`): a game takes such a peer,
/// the debug control channel does not — `control_only` refuses it before the handshake is
/// answered.
///
/// A non-empty `udp_offer` (`<cid>:<session key>`, [`seal::offer`]) rides the 101 response as
/// an `X-Loft-UDP` header —
/// the transport negotiation is **fully kernel-internal** (the game developer
/// never manages transport directly).  Browsers
/// cannot read upgrade-response headers from JS and ignore it; a native
/// client's kernel reads it and auto-hellos, earning the UDP fast path with
/// zero meaning-level code on either side.
fn ws_upgrade(
    mut stream: TcpStream,
    udp_offer: &str,
    control_only: bool,
) -> Option<(TcpStream, bool, bool)> {
    // BSD/macOS accepted sockets INHERIT the listener's non-blocking flag
    // (Linux ones don't): force blocking before the bounded head read, or
    // the first byte EAGAINs instantly and every upgrade drops.
    stream.set_nonblocking(false).ok()?;
    // The upgrade request is in flight from a live client; bound the read.
    stream
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    let mut buf = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    let by = std::time::Instant::now() + MESSAGE_BUDGET;
    // Read header bytes until CRLFCRLF (unbuffered — no over-read).
    while !buf.ends_with(b"\r\n\r\n") {
        if std::time::Instant::now() > by {
            return None; // a head that keeps arriving a byte at a time
        }
        match crate::net_profile::time(
            "ws_upgrade/header_read",
            Some(Duration::from_millis(500)),
            || stream.read(&mut byte),
        ) {
            Ok(1) => buf.push(byte[0]),
            _ => return None,
        }
        if buf.len() > 16 * 1024 {
            return None; // header flood
        }
    }
    let head = String::from_utf8_lossy(&buf);
    // `@C172` — a debug agent names this run's token in its request (`/ws?t=…`).
    let agent = crate::debug_token::admits(crate::debug_token::request_target(&head));
    let mut key = None;
    let mut is_upgrade = false;
    let mut foreign_page = false;
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "upgrade" => is_upgrade = v.trim().eq_ignore_ascii_case("websocket"),
                "sec-websocket-key" => key = Some(v.trim().to_string()),
                "origin" => foreign_page = crate::ws_handshake::foreign_origin(v),
                _ => {}
            }
        }
    }
    let key = key?;
    if !is_upgrade || (control_only && (foreign_page || !agent)) {
        return None;
    }
    let accept = crate::ws_handshake::ws_accept_key(&key);
    let udp_header = if udp_offer.is_empty() {
        String::new()
    } else {
        format!("X-Loft-UDP: {udp_offer}\r\n")
    };
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n{udp_header}\r\n"
    );
    stream.write_all(resp.as_bytes()).ok()?;
    // Frame phase: short timeout bounds a torn frame; the peek keeps idle free.
    stream
        .set_read_timeout(Some(Duration::from_millis(20)))
        .ok()?;
    Some((stream, foreign_page, agent))
}

/// How long one message may take to arrive once its first bytes are here: the upgrade
/// request's head, and a frame.  The socket's read timeout bounds ONE read, and the pump
/// serves every peer from one thread — a peer that sends a byte per read would hold it for
/// as long as it liked.
#[cfg(not(target_arch = "wasm32"))]
const MESSAGE_BUDGET: Duration = Duration::from_secs(5);

/// How much one pump reads from one peer, and how much the event queue holds before a pump reads
/// no more.  Frames past either wait in the socket, where TCP's own window slows the peer that
/// sends them: one peer streaming frames neither holds the pump nor grows memory without bound,
/// and nothing it sent is dropped (`loft_engine.h` keeps the same four numbers).
#[cfg(not(target_arch = "wasm32"))]
const PEER_FRAMES_PER_PUMP: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const PEER_BYTES_PER_PUMP: usize = 1 << 20;
#[cfg(not(target_arch = "wasm32"))]
const QUEUE_EVENTS_MAX: usize = 4096;
#[cfg(not(target_arch = "wasm32"))]
const QUEUE_BYTES_MAX: usize = 64 << 20;

/// What a pump reads from one peer so far, and whether it may read another frame.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct PeerBudget {
    frames: usize,
    bytes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl PeerBudget {
    fn open(&self, events: &std::collections::VecDeque<Event>, queued: usize) -> bool {
        self.frames < PEER_FRAMES_PER_PUMP
            && self.bytes < PEER_BYTES_PER_PUMP
            && events.len() < QUEUE_EVENTS_MAX
            && queued < QUEUE_BYTES_MAX
    }

    fn took(&mut self, payload: &str) {
        self.frames += 1;
        self.bytes += payload.len();
    }
}

/// The payload bytes the queue holds.
#[cfg(not(target_arch = "wasm32"))]
fn queued_bytes(events: &std::collections::VecDeque<Event>) -> usize {
    events.iter().map(|e| e.payload.len()).sum()
}

/// `read_exact` that also ends when `by` passes: `false` on a closed socket, a read error or
/// a timeout, or a message still arriving at `by`.
#[cfg(not(target_arch = "wasm32"))]
fn read_exact_by(stream: &mut impl Read, buf: &mut [u8], by: std::time::Instant) -> bool {
    let mut got = 0;
    while got < buf.len() {
        if std::time::Instant::now() > by {
            return false;
        }
        match stream.read(&mut buf[got..]) {
            Ok(0) => return false,
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
enum FrameRead {
    None,
    Text(String),
    Closed,
}

#[cfg(not(target_arch = "wasm32"))]
/// Read one frame if pending — **peek first** (idle costs µs), then
/// unbuffered `read_exact` for the in-flight frame.
/// `from_client`: it comes from a client of ours, and must be masked.
fn read_frame(stream: &mut TcpStream, from_client: bool) -> FrameRead {
    let mut hdr = [0u8; 2];
    let _ = stream.set_nonblocking(true);
    let peeked = stream.peek(&mut hdr);
    let _ = stream.set_nonblocking(false);
    match peeked {
        Ok(0) => return FrameRead::Closed,
        // One byte is enough to start: the frame is then read within its budget.  Waiting for a
        // second byte by peeking can wait for ever, because a peek consumes nothing: when that
        // byte is the last the receive window allowed, the window opens again only once it is read.
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
            return FrameRead::None;
        }
        Err(_) => return FrameRead::Closed,
    }
    let by = std::time::Instant::now() + MESSAGE_BUDGET;
    if !read_exact_by(stream, &mut hdr, by) {
        return FrameRead::Closed;
    }
    let opcode = hdr[0] & 0x0F;
    let masked = hdr[1] & 0x80 != 0;
    // A client's frame is masked or the connection ends (RFC 6455 § 5.1).
    if from_client && !masked {
        return FrameRead::Closed;
    }
    let mut len = u64::from(hdr[1] & 0x7F);
    if len == 126 {
        let mut b = [0u8; 2];
        if !read_exact_by(stream, &mut b, by) {
            return FrameRead::Closed;
        }
        len = u64::from(u16::from_be_bytes(b));
    } else if len == 127 {
        let mut b = [0u8; 8];
        if !read_exact_by(stream, &mut b, by) {
            return FrameRead::Closed;
        }
        len = u64::from_be_bytes(b);
    }
    if len > 16 * 1024 * 1024 {
        return FrameRead::Closed; // bound a hostile length
    }
    let mut mask = [0u8; 4];
    if masked && !read_exact_by(stream, &mut mask, by) {
        return FrameRead::Closed;
    }
    let mut payload = vec![0u8; usize::try_from(len).unwrap_or(0)];
    if !read_exact_by(stream, &mut payload, by) {
        return FrameRead::Closed;
    }
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    match opcode {
        0x1 => FrameRead::Text(String::from_utf8_lossy(&payload).into_owned()),
        0x8 => FrameRead::Closed,
        0x9 => {
            // PING → PONG, then report nothing pending this turn.
            let _ = write_frame(stream, 0xA, &payload);
            FrameRead::None
        }
        _ => FrameRead::None, // binary/pong/continuation: ignored in v1
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Write one unmasked server frame.
fn write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | opcode);
    if payload.len() <= 125 {
        frame.push(payload.len() as u8);
    } else if payload.len() <= 0xFFFF {
        frame.push(126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame)
}

/// The program ends behind what it just wrote to `stream`: the peer is told that nothing follows, and
/// has a second to read it and close.  Windows resets the connections of a process that ends, and a
/// reset takes away what the peer has not read yet.
#[cfg(not(target_arch = "wasm32"))]
fn read_before_the_end(stream: &mut TcpStream) {
    let by = std::time::Instant::now() + Duration::from_secs(1);
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut rest = [0u8; 256];
    while std::time::Instant::now() < by {
        match stream.read(&mut rest) {
            Ok(0) => return,
            Err(e) if e.kind() != ErrorKind::WouldBlock && e.kind() != ErrorKind::TimedOut => {
                return;
            }
            _ => {}
        }
    }
}

// ── The natives (registered in native.rs; declared in lib/engine_host) ──────

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_listen(port, tick_interval_us) -> boolean` — binds the WS listener
/// and, on the same port number, the state-sync UDP socket (05a).  A UDP bind
/// failure is a warning, not an error: everything rides WS until a restart.
pub fn n_kernel_listen(stores: &mut Stores, stack: &mut DbRef) {
    let tick_us = stores.get::<i64>(stack);
    let port = stores.get::<i64>(stack);
    let ok = listen_impl(&mut stores.engine, port, tick_us);
    stores.put(stack, ok);
}

/// The listen body, shared by the bytecode-stack native and the typed
/// (`--native` codegen) twin — one implementation, two calling conventions.
#[cfg(not(target_arch = "wasm32"))]
fn listen_impl(e: &mut EngineCx, port: i64, tick_us: i64) -> bool {
    crate::platform::bind_tcp_handover(port as u16)
        .map(|listener| {
            let _ = listener.set_nonblocking(true);
            let udp = match crate::platform::bind_udp_handover(port as u16) {
                Ok(s) => {
                    let _ = s.set_nonblocking(true);
                    Some(s)
                }
                Err(e) => {
                    eprintln!("engine_host: UDP bind on {port} failed ({e}); state-sync rides WS");
                    None
                }
            };
            {
                e.kernel = Some(Kernel {
                    listener,
                    udp,
                    conns: Vec::new(),
                    net: Vec::new(),
                    events: VecDeque::new(),
                    last: Event {
                        cid: -1,
                        kind: -1,
                        payload: String::new(),
                        status: 0,
                    },
                    last_sync: (-1, -1, String::new()),
                    start: Instant::now(),
                    tick_interval_us: tick_us.max(1),
                    last_tick_us: 0,
                    warned_oversize: false,
                    alive: true,
                    debug_names: std::collections::HashMap::new(),
                    foreign_pages: std::collections::HashSet::new(),
                    debug_agents: std::collections::HashSet::new(),
                    debug_relay: std::collections::HashMap::new(),
                });
            }
            // `@C172` — an agent names this token when it opens its socket on the game port.
            if debug_control_enabled() {
                match crate::debug_token::token() {
                    Some(t) => println!("engine_host: debug token {t}"),
                    None => {
                        eprintln!("engine_host: no debug control: no random source for its token")
                    }
                }
            }
            // Swap-resume handshake: when this process was
            // booted as a swap target, the parent polls this file; touching
            // it means "the new build is serving" and the parent retires.
            if let Ok(ready) = std::env::var("LOFT_SWAP_READY") {
                let _ = crate::file_access::write(&ready, b"serving");
                eprintln!("loft-swap: new build serving on port {port} (ready file touched)");
            }
        })
        .is_some()
}

#[cfg(not(target_arch = "wasm32"))]
/// Drain every pending datagram into the conflation slots; bind/refresh UDP
/// paths; expire silent ones.  Called from the pump sweep — datagram arrivals
/// do NOT count as loop work (they conflate; the tick reads the newest).
fn pump_udp(k: &mut Kernel, sync: &SyncIds) {
    let Some(udp) = k.udp.as_ref() else {
        return;
    };
    let now = k.now_us();
    let mut buf = [0u8; 2048];
    loop {
        let (len, from) = match udp.recv_from(&mut buf) {
            Ok(r) => r,
            Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(_) => break,
        };
        // The tag is checked before anything else: a datagram that does not open under its
        // connection's key changes no path, keepalive or slot (see `seal`).
        let d = &buf[..len];
        let Some(cid) = seal::cid_of(d) else {
            continue;
        };
        if !k.conns.get(cid).is_some_and(Option::is_some) {
            continue;
        }
        let net = &mut k.net[cid];
        let Some(key) = net.key.as_ref() else {
            continue;
        };
        let Some((kind, seq, payload)) = seal::open(key, seal::TO_LISTENER, d) else {
            continue;
        };
        if !matches!(kind, b'H' | b'K' | b'S') {
            continue;
        }
        // A seq taken once is never taken again: a replay changes nothing either.
        let Some(newest) = net.rx.admit(seq) else {
            continue;
        };
        // The source address is where to send, not who is speaking: the newest datagram
        // moves the path (NAT rebinding), any authenticated one keeps it alive.
        match net.path.as_mut() {
            Some(p) => {
                p.last_seen_us = now;
                if newest {
                    p.addr = from;
                }
            }
            None if newest => {
                net.path = Some(UdpPath {
                    addr: from,
                    last_seen_us: now,
                });
            }
            None => {}
        }
        match kind {
            b'H' => {
                // The hello's ack, to wherever the path now points.
                if let Some(addr) = net.path.as_ref().map(|p| p.addr) {
                    net.out_seq += 1;
                    let ack = seal::seal(
                        key,
                        seal::TO_CLIENT,
                        b'A',
                        cid as u32,
                        net.out_seq as u64,
                        b"",
                    );
                    let _ = udp.send_to(&ack, addr);
                }
            }
            b'S' => {
                // Conflate per (sender, msg_id): two sync kinds from one client each keep
                // their own newest; stale/reordered seqs drop.
                if let Ok(payload) = std::str::from_utf8(payload) {
                    conflate_slot(sync, &mut net.slots, seq, payload);
                }
            }
            _ => {} // `K` (keepalive): the refresh above is all it does
        }
    }
    // Expire silent paths — sends fall back to WS transparently.
    for n in &mut k.net {
        if n.path
            .as_ref()
            .is_some_and(|p| now - p.last_seen_us > UDP_TIMEOUT_US)
        {
            n.path = None;
        }
    }
}

/// `kernel_pump() -> integer` — accept pending connections and drain every
/// ready frame into the event queue; returns the number of events enqueued.
/// One sweep, non-blocking throughout (idle clients cost a peek-µs each).
#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_pump(stores: &mut Stores, stack: &mut DbRef) {
    let n = with_kernel_ctl(&mut stores.engine, pump_kernel).unwrap_or(0);
    stores.put(stack, n);
}

/// The pump body, shared by both calling conventions.
#[cfg(not(target_arch = "wasm32"))]
fn pump_kernel(k: &mut Kernel, ctl: &mut EngineCtl) -> i64 {
    drain_http_done(&mut k.events);
    {
        let mut added = 0i64;
        // Accept every pending connection this turn.
        loop {
            match k.listener.accept() {
                Ok((stream, _)) => {
                    let cid = k
                        .conns
                        .iter()
                        .position(Option::is_none)
                        .unwrap_or(k.conns.len());
                    // Mint the session key BEFORE the upgrade so the 101 response
                    // carries the same key `ClientNet` stores — the whole
                    // negotiation stays kernel-internal.
                    let key = k.fresh_key();
                    let offer = key
                        .as_ref()
                        .map_or_else(String::new, |key| seal::offer(cid, key));
                    if let Some((s, foreign_page, agent)) = ws_upgrade(stream, &offer, false) {
                        // A reused cid starts fresh here too.
                        if foreign_page {
                            k.foreign_pages.insert(cid);
                        } else {
                            k.foreign_pages.remove(&cid);
                        }
                        if agent {
                            k.debug_agents.insert(cid);
                        } else {
                            k.debug_agents.remove(&cid);
                        }
                        let net = ClientNet::new(key);
                        if cid == k.conns.len() {
                            k.conns.push(Some(s));
                            k.net.push(net);
                        } else {
                            k.conns[cid] = Some(s);
                            k.net[cid] = net; // reused cid starts fresh
                        }
                        k.events.push_back(Event {
                            cid: cid as i64,
                            kind: 0,
                            payload: String::new(),
                            status: 0,
                        });
                        added += 1;
                    }
                }
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        // Read ready frames from every connection, each within its budget (`PeerBudget`):
        // the kernel never blocks on a quiet socket, and a busy one waits for the next pump.
        let mut queued = queued_bytes(&k.events);
        for cid in 0..k.conns.len() {
            let mut budget = PeerBudget::default();
            while budget.open(&k.events, queued)
                && let Some(stream) = k.conns[cid].as_mut()
            {
                match read_frame(stream, true) {
                    FrameRead::None => break,
                    FrameRead::Text(payload) => {
                        budget.took(&payload);
                        // Debug control channel: `D!:`
                        // frames are kernel-handled (the game script never
                        // sees them), gated on LOFT_DEBUG_CONTROL=1 and a
                        // LOOPBACK peer.
                        if let Some(cmd) = payload.strip_prefix("D!:") {
                            handle_debug_control(k, ctl, cid, cmd);
                            continue;
                        }
                        // Wire-schema routing on the inbound reliable carrier
                        // too: a sync-class frame (a phone's pose) conflates
                        // exactly like a datagram — the server script reads
                        // ONE surface (sync_next) regardless of the sender's
                        // transport.
                        if is_sync_msg(&ctl.sync_ids, &payload) {
                            conflate_ws(&ctl.sync_ids, &mut k.net[cid].slots, &payload);
                        } else {
                            queued += payload.len();
                            k.events.push_back(Event {
                                cid: cid as i64,
                                kind: 1,
                                payload,
                                status: 0,
                            });
                            added += 1;
                        }
                    }
                    FrameRead::Closed => {
                        disconnect(k, cid);
                        added += 1;
                        break;
                    }
                }
            }
        }
        // 05a: conflate pending state-sync datagrams (not counted as work —
        // the tick reads the newest; see pump_udp).
        pump_udp(k, &ctl.sync_ids);
        added
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Close a connection slot: the session key dies with the WS session (the UDP path
/// and conflation slot go with it) and a disconnect event is queued.
fn disconnect(k: &mut Kernel, cid: usize) {
    k.conns[cid] = None;
    k.net[cid] = ClientNet::new(None);
    k.events.push_back(Event {
        cid: cid as i64,
        kind: 2,
        payload: String::new(),
        status: 0,
    });
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_next_event() -> boolean` — pop the queue head into the event
/// getters below.
pub fn n_kernel_next_event(stores: &mut Stores, stack: &mut DbRef) {
    let got = with_kernel(&mut stores.engine, |k| match k.events.pop_front() {
        Some(ev) => {
            k.last = ev;
            true
        }
        None => false,
    })
    .unwrap_or(false);
    stores.put(stack, got);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_event_cid(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_kernel(&mut stores.engine, |k| k.last.cid).unwrap_or(-1);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_event_kind(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_kernel(&mut stores.engine, |k| k.last.kind).unwrap_or(-1);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// Destination-passing text return (the convention for text-producing
/// natives): the caller allocates the destination and passes its `DbRef`;
/// routed by `is_text_dest_native("n_kernel_event_payload")`.
pub fn n_kernel_event_payload_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = with_kernel(&mut stores.engine, |k| k.last.payload.clone()).unwrap_or_default();
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_tick_due() -> boolean` — drift-free: when a tick is due, advance
/// `last_tick += interval` (never `= now`), so missed time is caught up tick
/// by tick instead of silently dropped.
pub fn n_kernel_tick_due(stores: &mut Stores, stack: &mut DbRef) {
    let due = with_kernel(&mut stores.engine, tick_due_kernel).unwrap_or(false);
    stores.put(stack, due);
}

#[cfg(not(target_arch = "wasm32"))]
fn tick_due_kernel(k: &mut Kernel) -> bool {
    let now = k.start.elapsed().as_micros() as i64;
    if now - k.last_tick_us >= k.tick_interval_us {
        if k.last_tick_us == 0 {
            k.last_tick_us = now; // first tick anchors the grid
        } else {
            k.last_tick_us += k.tick_interval_us;
        }
        true
    } else {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Deliver one message to one client, routed by the wire-schema table: a
/// sync-class message (`sync_class(msg_id)`) rides a seq-stamped datagram
/// when the client's UDP path is bound; everything else — and every client
/// without a path — gets a WS frame.  ONE function, the fastest path that
/// client supports; meaning never branches on transport.
fn deliver(k: &mut Kernel, cid: usize, msg: &str, sync: bool) -> bool {
    if sync
        && let Some(net) = k.net.get_mut(cid)
        && let Some(addr) = net.path.as_ref().map(|p| p.addr)
        && let Some(key) = net.key.as_ref()
        && let Some(udp) = k.udp.as_ref()
    {
        net.out_seq += 1;
        let dgram = seal::seal(
            key,
            seal::TO_CLIENT,
            b'S',
            cid as u32,
            net.out_seq as u64,
            msg.as_bytes(),
        );
        if dgram.len() > UDP_MAX_DATAGRAM {
            if !k.warned_oversize {
                k.warned_oversize = true;
                eprintln!(
                    "engine_host: dropped a {} B sync datagram (cap {} B; \
                     state frames must stay small — bulk belongs on the WS channel)",
                    dgram.len(),
                    UDP_MAX_DATAGRAM
                );
            }
            return false;
        }
        return udp.send_to(&dgram, addr).is_ok();
    }
    // Event class, or no UDP path: the reliable channel.
    let Some(Some(stream)) = k.conns.get_mut(cid) else {
        return false;
    };
    if write_frame(stream, 0x1, msg.as_bytes()).is_err() {
        disconnect(k, cid);
        return false;
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_send(cid, msg) -> boolean` — class-routed delivery (see `deliver`).
pub fn n_kernel_send(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<Str>(stack).str().to_owned();
    let cid = stores.get::<i64>(stack);
    let sync = is_sync_msg(&stores.engine.ctl.sync_ids, &msg);
    let ok =
        with_kernel(&mut stores.engine, |k| deliver(k, cid as usize, &msg, sync)).unwrap_or(false);
    stores.put(stack, ok);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_broadcast(msg) -> integer` — class-routed delivery to every live
/// connection (each client gets its own fastest path); returns the delivery
/// count.  A failed WS send disconnects that client.
pub fn n_kernel_broadcast(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<Str>(stack).str().to_owned();
    let sync = is_sync_msg(&stores.engine.ctl.sync_ids, &msg);
    let n = with_kernel(&mut stores.engine, |k| {
        let mut sent = 0i64;
        for cid in 0..k.conns.len() {
            if k.conns[cid].is_none() {
                continue;
            }
            if deliver(k, cid, &msg, sync) {
                sent += 1;
            }
        }
        sent
    })
    .unwrap_or(0);
    stores.put(stack, n);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_idle(max_us)` — sleep, but never past the next tick boundary.
/// Called by the loft loop only when a turn produced no work.
pub fn n_kernel_idle(stores: &mut Stores, stack: &mut DbRef) {
    let max_us = stores.get::<i64>(stack);
    let sleep_us = with_kernel(&mut stores.engine, |k| {
        let now = k.start.elapsed().as_micros() as i64;
        let until_tick = if k.last_tick_us == 0 {
            k.tick_interval_us
        } else {
            (k.last_tick_us + k.tick_interval_us - now).max(0)
        };
        max_us.clamp(0, until_tick.max(1))
    })
    .unwrap_or(max_us.max(0));
    std::thread::sleep(Duration::from_micros(sleep_us as u64));
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_clients() -> integer` — live connection count (diagnostics).
pub fn n_kernel_clients(stores: &mut Stores, stack: &mut DbRef) {
    let n = with_kernel(&mut stores.engine, |k| {
        k.conns.iter().filter(|c| c.is_some()).count() as i64
    })
    .unwrap_or(0);
    stores.put(stack, n);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_alive() -> boolean` — `run`'s loop condition; false after
/// `kernel_stop()` (the windowed listener's window-close exit).
pub fn n_kernel_alive(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_kernel(&mut stores.engine, |k| k.alive).unwrap_or(false);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_stop()` — mark the listener done so `run` returns at the top of
/// its next turn (mirror of the connector's `client_stop`).
pub fn n_kernel_stop(stores: &mut Stores, _stack: &mut DbRef) {
    let _ = with_kernel(&mut stores.engine, |k| k.alive = false);
}

/// `kernel_frame()` — the per-turn yield point in `run`'s loop: a no-op on
/// native (the loop owns its thread), a frame-yield in the browser.  The
/// listener twin of `kernel_client_frame`, so a windowed LISTENER frames too.
pub fn n_kernel_frame(_stores: &mut Stores, _stack: &mut DbRef) {}

/// The local-event enqueue shared by both calling conventions: window input
/// (or any script-side source) becomes an ordinary events-class message —
/// `cid: -1` marks local origin, handlers treat keys and remote messages
/// identically (and K4-style intent shipping serializes the SAME stream).
/// Posts to the active role's queue: connector/local first, else listener.
/// False = no kernel is booted.
#[cfg(not(target_arch = "wasm32"))]
fn post_impl(e: &mut EngineCx, msg: &str) -> bool {
    let ev = |payload: String| Event {
        cid: -1,
        kind: 1,
        payload,
        status: 0,
    };
    if with_client(e, |c| c.events.push_back(ev(msg.to_string()))).is_some() {
        return true;
    }
    with_kernel(e, |k| k.events.push_back(ev(msg.to_string()))).is_some()
}

#[cfg(not(target_arch = "wasm32"))]
/// `post(msg) -> boolean` — see [`post_impl`].
pub fn n_kernel_post(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<Str>(stack).str().to_owned();
    let ok = post_impl(&mut stores.engine, &msg);
    stores.put(stack, ok);
}

// ── 05a — the state-sync UDP channel ────────────────────────────────────────

#[cfg(not(target_arch = "wasm32"))]
/// `udp_bound(cid) -> boolean` — does this client have a live UDP path?
pub fn n_kernel_udp_bound(stores: &mut Stores, stack: &mut DbRef) {
    let cid = stores.get::<i64>(stack);
    let v = with_kernel(&mut stores.engine, |k| {
        k.net.get(cid as usize).is_some_and(|n| n.path.is_some())
    })
    .unwrap_or(false);
    stores.put(stack, v);
}

/// `sync_class(msg_id)` — declare a `msg_id` as latest-value state in the
/// wire-schema table: `send`/`broadcast` then route messages of that kind to
/// the sync channel (datagram when the client can, WS frame when it can't)
/// and inbound datagrams of that kind conflate.  Data, not a per-call API —
/// the developer states what a message IS once; the kernel picks transports.
pub fn n_kernel_sync_class(stores: &mut Stores, stack: &mut DbRef) {
    let msg_id = stores.get::<i64>(stack);
    stores.engine.ctl.sync_ids.insert(msg_id, false);
}

/// `sync_class_keyed(msg_id)` — a sync kind whose payload's FIRST field is an
/// entity id: conflation keeps the newest per (peer, kind, entity), so one
/// kind carries N entities' latest-values ("state-sync keyed by cid").
pub fn n_kernel_sync_class_keyed(stores: &mut Stores, stack: &mut DbRef) {
    let msg_id = stores.get::<i64>(stack);
    stores.engine.ctl.sync_ids.insert(msg_id, true);
}

#[cfg(not(target_arch = "wasm32"))]
/// Deliver one PRIORITY KEYFRAME — a sync-stream sample promoted to
/// must-deliver (the class table's discontinuity rule: a bounce must not be
/// lost the way a smooth sample may be).  Rides the reliable channel, stamped
/// in the SAME seq space as the datagrams so the receiver's slots totally
/// order the two carriers: a bound connector gets an `S:`-framed WS frame
/// (it lands in the conflation slots, and any in-flight OLDER datagram is
/// then discarded as stale); an unbound peer (a web page) gets the plain
/// message — which is already its normal delivery.  WHAT counts as a
/// discontinuity is meaning; only delivery is mechanics.
fn deliver_keyframe(k: &mut Kernel, cid: usize, msg: &str) -> bool {
    let Some(net) = k.net.get_mut(cid) else {
        return false;
    };
    let framed = if net.path.is_some() {
        net.out_seq += 1;
        Some(format!("S:{}:{msg}", net.out_seq))
    } else {
        None
    };
    let Some(Some(stream)) = k.conns.get_mut(cid) else {
        return false;
    };
    let wire = framed.as_deref().unwrap_or(msg);
    if write_frame(stream, 0x1, wire.as_bytes()).is_err() {
        disconnect(k, cid);
        return false;
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_keyframe(cid, msg) -> boolean` — see `deliver_keyframe`.
pub fn n_kernel_keyframe(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<Str>(stack).str().to_owned();
    let cid = stores.get::<i64>(stack);
    let ok = with_kernel(&mut stores.engine, |k| {
        deliver_keyframe(k, cid as usize, &msg)
    })
    .unwrap_or(false);
    stores.put(stack, ok);
}

#[cfg(not(target_arch = "wasm32"))]
/// `sync_next() -> boolean` — load the next dirty conflation slot (newest
/// state from one client) into the getters below and mark it read.  Draining
/// inside `on_tick` gives late-latch by construction: the freshest datagram
/// that arrived before the tick is the one read.
pub fn n_kernel_sync_next(stores: &mut Stores, stack: &mut DbRef) {
    let got = with_kernel(&mut stores.engine, sync_next_kernel).unwrap_or(false);
    stores.put(stack, got);
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_next_kernel(k: &mut Kernel) -> bool {
    for cid in 0..k.net.len() {
        for slot in &mut k.net[cid].slots {
            if slot.dirty {
                slot.dirty = false;
                // The payload carries its own `<msg_id>:` framing, so the
                // drained message reads exactly like an event payload.
                k.last_sync = (cid as i64, slot.seq, slot.payload.clone());
                return true;
            }
        }
    }
    false
}

#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_sync_cid(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_kernel(&mut stores.engine, |k| k.last_sync.0).unwrap_or(-1);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_sync_seq(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_kernel(&mut stores.engine, |k| k.last_sync.1).unwrap_or(-1);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// Destination-passing text return — see `n_kernel_event_payload_dest`.
pub fn n_kernel_sync_payload_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = with_kernel(&mut stores.engine, |k| k.last_sync.2.clone()).unwrap_or_default();
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

// ── The connector role — the client-side kernel (one core, two roles) ───────
//
// A native client's half of the auto-path: connect + WS upgrade, read the
// `X-Loft-UDP` session key from the 101 head, auto-hello until acked, keepalive
// cadence (the phone-radio wake), class-routed `client_send`, and inbound
// conflation through the SAME `conflate_slot`/`SYNC_IDS` machinery the
// listener uses — the queue semantics never fork between roles.  The loft
// surface is `run_client(host, port, tick_us, on_event, on_tick)`, which
// returns when the server connection dies (a connector without a server has
// nothing left to do — unlike `run`, which serves forever).

#[cfg(not(target_arch = "wasm32"))]
/// Hello retry cadence while unbound (the ack races real traffic, so this is
/// a retry, not a timeout).
const HELLO_INTERVAL_US: i64 = 200_000;
#[cfg(not(target_arch = "wasm32"))]
/// Keepalive cadence once bound — far inside the listener's 3 s path timeout.
const KEEPALIVE_INTERVAL_US: i64 = 500_000;

#[cfg(not(target_arch = "wasm32"))]
struct ClientKernel {
    /// `None` = a local (transportless) client kernel: the same loop drives a
    /// windowed host with no server — ticks, swap machinery, and the debug
    /// control endpoint all work; sends report false, the pump reads nothing.
    conn: Option<TcpStream>,
    udp: Option<UdpSocket>,
    /// From the 101 head: this connection's cid and UDP session key; `None` = the server
    /// offered no UDP (everything WS).
    udp_seat: Option<(u32, seal::Key)>,
    /// The authenticated seqs taken from the server's datagrams.
    rx: seal::Replay,
    udp_bound: bool,
    last_hello_us: i64,
    last_keepalive_us: i64,
    out_seq: i64,
    /// Inbound conflation slots for the server's sync traffic (per msg_id).
    slots: Vec<SyncSlot>,
    /// (seq, payload) handed out by the last `client_sync_next`.
    last_sync: (i64, String),
    events: VecDeque<Event>,
    last: Event,
    start: Instant,
    tick_interval_us: i64,
    last_tick_us: i64,
    /// False once the server connection closed — `run_client` then returns.
    alive: bool,
    /// Client-side debug control endpoint.  A debuggable
    /// CLIENT has no game port a debugger could dial, so under
    /// LOFT_DEBUG_CONTROL=1 it announces its own loopback listener
    /// ("engine_host: debug control on 127.0.0.1:<port>" on stdout — the
    /// editor scrapes it exactly like a server's port announce).
    ctl_listener: Option<TcpListener>,
    ctl_conns: Vec<Option<TcpStream>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ClientKernel {
    fn now_us(&self) -> i64 {
        self.start.elapsed().as_micros() as i64
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn with_client<R>(e: &mut EngineCx, f: impl FnOnce(&mut ClientKernel) -> R) -> Option<R> {
    e.client.as_mut().map(f)
}

/// [`with_client`] for a body that also reaches the control part ([`EngineCtl`]).
#[cfg(not(target_arch = "wasm32"))]
fn with_client_ctl<R>(
    e: &mut EngineCx,
    f: impl FnOnce(&mut ClientKernel, &mut EngineCtl) -> R,
) -> Option<R> {
    let EngineCx { client, ctl, .. } = e;
    client.as_mut().map(|c| f(c, ctl))
}

#[cfg(not(target_arch = "wasm32"))]
/// Client→server frames are masked (RFC 6455 requires it, and the listener's
/// `read_frame` refuses one that is not).  The key must be unpredictable (§ 5.3): one an
/// observer can work out lets a page choose the bytes an intermediary sees, so each is a
/// SipHash, under keys the standard library draws from the OS once per thread, of a counter.
fn write_frame_masked(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | opcode);
    if payload.len() <= 125 {
        frame.push(0x80 | payload.len() as u8);
    } else if payload.len() <= 0xFFFF {
        frame.push(0x80 | 0x7E);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 0x7F);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    let mask = {
        use std::hash::{BuildHasher as _, Hasher as _};
        // A random key, published once, and one counter word (`@FR-C-Publish`): every frame
        // of the process hashes a new count, so no two frames share a mask.
        static KEYS: std::sync::OnceLock<std::collections::hash_map::RandomState> =
            std::sync::OnceLock::new();
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let mut h = KEYS
            .get_or_init(std::collections::hash_map::RandomState::new)
            .build_hasher();
        h.write_u64(n);
        (h.finish() as u32).to_be_bytes()
    };
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    stream.write_all(&frame)
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_connect(host, port, tick_interval_us) -> boolean` — TCP connect,
/// WS upgrade (the fixed RFC sample key: the key field is anti-cache, not
/// auth), capture the `X-Loft-UDP` session key, prepare the UDP socket.  Queues a
/// kind-0 event so `on_event` sees the connect like the listener side does.
pub fn n_kernel_connect(stores: &mut Stores, stack: &mut DbRef) {
    let tick_us = stores.get::<i64>(stack);
    let port = stores.get::<i64>(stack);
    let host = stores.get::<Str>(stack).str().to_owned();
    let ok = client_connect(&mut stores.engine, &host, port as u16, tick_us).is_some();
    stores.put(stack, ok);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_local(tick_interval_us) -> boolean` — boot the client kernel with
/// NO transport: a standalone windowed host gets the same loop (drift-free
/// ticks, swap machinery, debug control endpoint, frame yield) without a
/// server.  `client_send` reports false; the event queue only ever holds
/// what a future local source enqueues.
pub fn n_kernel_local(stores: &mut Stores, stack: &mut DbRef) {
    let tick_us = stores.get::<i64>(stack);
    local_init(&mut stores.engine, tick_us);
    stores.put(stack, true);
}

#[cfg(not(target_arch = "wasm32"))]
fn local_init(e: &mut EngineCx, tick_us: i64) {
    {
        e.client = Some(ClientKernel {
            conn: None,
            udp: None,
            udp_seat: None,
            rx: seal::Replay::default(),
            udp_bound: false,
            last_hello_us: i64::MIN / 2,
            last_keepalive_us: 0,
            out_seq: 0,
            slots: Vec::new(),
            last_sync: (-1, String::new()),
            // No peer, so no kind-0 connect event — the queue starts empty.
            events: VecDeque::new(),
            last: Event {
                cid: -1,
                kind: -1,
                payload: String::new(),
                status: 0,
            },
            start: Instant::now(),
            tick_interval_us: tick_us.max(1),
            last_tick_us: 0,
            alive: true,
            ctl_listener: bind_ctl_listener(),
            ctl_conns: Vec::new(),
        });
        // Swap-resume handshake: a local kernel's "serving" is
        // simply BOOTED — same signal as the connector's connected.
        if let Ok(ready) = std::env::var("LOFT_SWAP_READY") {
            let _ = crate::file_access::write(&ready, b"connected");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn client_connect(e: &mut EngineCx, host: &str, port: u16, tick_us: i64) -> Option<()> {
    use std::net::ToSocketAddrs;
    let addr = (host, port).to_socket_addrs().ok()?.next()?;
    // Seat reconnect semantics: a build swap closes every
    // connection and the new process binds moments later; retry the dial
    // across that gap (5 s ≫ the measured handover) so `run_client` in a
    // `while` wrapper rides a swap through.  First-connect failures to a
    // dead host still fail fast enough for scripts (one bounded window).
    let dial_deadline = Instant::now() + Duration::from_secs(5);
    let mut conn = loop {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
            Ok(c) => break c,
            Err(_) if Instant::now() < dial_deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => return None,
        }
    };
    conn.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let req = format!(
        "GET /ws HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    conn.write_all(req.as_bytes()).ok()?;
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match conn.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
        if head.len() > 16 * 1024 {
            return None;
        }
    }
    let head = String::from_utf8_lossy(&head);
    if !head.contains(" 101 ") {
        return None;
    }
    let udp_seat = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("x-loft-udp") {
            seal::parse_offer(v)
        } else {
            None
        }
    });
    // Frame phase: the listener's peek pattern bounds idle reads.
    conn.set_read_timeout(Some(Duration::from_millis(20)))
        .ok()?;
    let udp = if udp_seat.is_none() {
        None
    } else {
        UdpSocket::bind("0.0.0.0:0").ok().and_then(|s| {
            s.connect(addr).ok()?;
            s.set_nonblocking(true).ok()?;
            Some(s)
        })
    };
    {
        e.client = Some(ClientKernel {
            conn: Some(conn),
            udp,
            udp_seat,
            rx: seal::Replay::default(),
            udp_bound: false,
            last_hello_us: i64::MIN / 2,
            last_keepalive_us: 0,
            out_seq: 0,
            slots: Vec::new(),
            last_sync: (-1, String::new()),
            events: {
                let mut q = VecDeque::new();
                q.push_back(Event {
                    cid: 0,
                    kind: 0,
                    payload: String::new(),
                    status: 0,
                });
                q
            },
            last: Event {
                cid: -1,
                kind: -1,
                payload: String::new(),
                status: 0,
            },
            start: Instant::now(),
            tick_interval_us: tick_us.max(1),
            last_tick_us: 0,
            alive: true,
            ctl_listener: bind_ctl_listener(),
            ctl_conns: Vec::new(),
        });
        // Swap-resume handshake, CLIENT form: a client's
        // "serving" is CONNECTED.  Touching the file tells the retiring
        // parent the new build is live (mirror of listen_impl's signal).
        if let Ok(ready) = std::env::var("LOFT_SWAP_READY") {
            let _ = crate::file_access::write(&ready, b"connected");
            eprintln!("loft-swap: new build connected (ready file touched)");
        }
        Some(())
    }
}

/// Bind the client's loopback debug-control listener (None unless
/// LOFT_DEBUG_CONTROL=1).  Ephemeral port, announced on stdout.
#[cfg(not(target_arch = "wasm32"))]
fn bind_ctl_listener() -> Option<TcpListener> {
    if !debug_control_enabled() {
        return None;
    }
    // `@C172` — no token, no channel: a host whose random source fails opens none.
    let Some(token) = crate::debug_token::token() else {
        eprintln!("engine_host: no debug control: no random source for its token");
        return None;
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let _ = listener.set_nonblocking(true);
    if let Ok(addr) = listener.local_addr() {
        println!(
            "engine_host: debug control on 127.0.0.1:{} token {token}",
            addr.port()
        );
    }
    Some(listener)
}

/// Accept + serve the client's control connections: upgrade new dials, read
/// `D!:` frames, dispatch through the SAME command core the server side
/// uses.  Replies ride the control conn (see `debug_send`'s role routing).
#[cfg(not(target_arch = "wasm32"))]
fn pump_ctl(c: &mut ClientKernel, ctl: &mut EngineCtl) {
    let Some(listener) = c.ctl_listener.as_ref() else {
        return;
    };
    while let Ok((stream, _)) = listener.accept() {
        // This endpoint is the control channel alone: another site's page is not served.
        // `ws_upgrade` refuses a request that does not name this run's token (`@C172`).
        if let Some((upgraded, _, _)) = ws_upgrade(stream, "", true) {
            let slot = c.ctl_conns.iter().position(Option::is_none);
            match slot {
                Some(i) => c.ctl_conns[i] = Some(upgraded),
                None => c.ctl_conns.push(Some(upgraded)),
            }
        }
    }
    for i in 0..c.ctl_conns.len() {
        while let Some(stream) = c.ctl_conns[i].as_mut() {
            match read_frame(stream, true) {
                FrameRead::None => break,
                FrameRead::Text(payload) => {
                    if let Some(cmd) = payload.strip_prefix("D!:") {
                        let reply = debug_cmd_dispatch(ctl, i as i64, cmd);
                        if let Some(msg) = reply
                            && let Some(stream) = c.ctl_conns[i].as_mut()
                        {
                            let _ = write_frame(stream, 1, msg.as_bytes());
                        }
                        if QUIT_AFTER_REPLY.load(std::sync::atomic::Ordering::Relaxed) {
                            if let Some(stream) = c.ctl_conns[i].as_mut() {
                                read_before_the_end(stream);
                            }
                            std::process::exit(0);
                        }
                    }
                }
                FrameRead::Closed => {
                    c.ctl_conns[i] = None;
                    break;
                }
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_client_pump() -> integer` — drain server WS frames into the event
/// queue and server datagrams into the conflation slots; drive the hello /
/// keepalive cadences.  Datagram arrivals are not counted as work (they
/// conflate; the tick reads the newest — same rule as the listener).
pub fn n_kernel_client_pump(stores: &mut Stores, stack: &mut DbRef) {
    let n = with_client_ctl(&mut stores.engine, pump_client).unwrap_or(0);
    stores.put(stack, n);
}

/// The connector pump body, shared by both calling conventions.
#[cfg(not(target_arch = "wasm32"))]
fn pump_client(c: &mut ClientKernel, ctl: &mut EngineCtl) -> i64 {
    pump_ctl(c, ctl); // the debug control endpoint rides every pump (incl. pauses)
    drain_http_done(&mut c.events);
    {
        let mut added = 0i64;
        // WS frames: events from the server — except `S:`-framed keyframes,
        // which are promoted sync samples riding the reliable channel in the
        // datagram seq space: they conflate (the tick reads the newest, and
        // an in-flight older datagram becomes stale), never queue.
        let mut queued = queued_bytes(&c.events);
        let mut budget = PeerBudget::default();
        while c.alive && budget.open(&c.events, queued) {
            let Some(conn) = c.conn.as_mut() else { break };
            match read_frame(conn, false) {
                FrameRead::None => break,
                FrameRead::Text(payload) => {
                    budget.took(&payload);
                    if let Some(rest) = payload.strip_prefix("S:")
                        && let Some((seq_s, body)) = rest.split_once(':')
                        && let Ok(seq) = seq_s.parse::<i64>()
                    {
                        conflate_slot(&ctl.sync_ids, &mut c.slots, seq, body);
                        continue;
                    }
                    // Plain sync-class frames (the pre-bind fallback) conflate
                    // too — the script's surface is sync_next either way.
                    if is_sync_msg(&ctl.sync_ids, &payload) {
                        conflate_ws(&ctl.sync_ids, &mut c.slots, &payload);
                        continue;
                    }
                    queued += payload.len();
                    c.events.push_back(Event {
                        cid: 0,
                        kind: 1,
                        payload,
                        status: 0,
                    });
                    added += 1;
                }
                FrameRead::Closed => {
                    c.alive = false;
                    c.udp_bound = false;
                    c.events.push_back(Event {
                        cid: 0,
                        kind: 2,
                        payload: String::new(),
                        status: 0,
                    });
                    added += 1;
                }
            }
        }
        pump_client_datagrams(c, ctl);
        added
    }
}

/// The client's datagrams: the ack and the server's sync traffic in, the hello and the
/// keepalive out.
#[cfg(not(target_arch = "wasm32"))]
fn pump_client_datagrams(c: &mut ClientKernel, ctl: &EngineCtl) {
    if let Some(udp) = c.udp.as_ref() {
        // Measurement-only loss injection (`LOFT_UDP_DROP_NTH=N`): drops every
        // Nth received sync datagram deterministically so sync-class degradation
        // under packet loss can be exercised on loopback.  Read once; 0 = off.
        static RECV_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let drop_nth: u64 = *crate::env_once!(@value u64,
            std::env::var("LOFT_UDP_DROP_NTH")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0));
        let mut buf = [0u8; 2048];
        loop {
            let len = match udp.recv(&mut buf) {
                Ok(l) => l,
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            };
            // The server's datagrams carry this connection's cid and open under its
            // key, each seq once; anything else changes nothing (see `seal`).
            let d = &buf[..len];
            let Some((cid, key)) = c.udp_seat.as_ref() else {
                break;
            };
            if seal::cid_of(d) != Some(*cid as usize) {
                continue;
            }
            let Some((kind, seq, payload)) = seal::open(key, seal::TO_CLIENT, d) else {
                continue;
            };
            if !matches!(kind, b'A' | b'S') || c.rx.admit(seq).is_none() {
                continue;
            }
            if kind == b'A' {
                c.udp_bound = true;
            } else if let Ok(payload) = std::str::from_utf8(payload) {
                if drop_nth > 0 {
                    let nth = RECV_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    if nth.is_multiple_of(drop_nth) {
                        continue; // injected loss — the datagram never existed
                    }
                }
                conflate_slot(&ctl.sync_ids, &mut c.slots, seq, payload);
            }
        }
        // Hello until acked; keepalive once bound (the radio wake).
        let now = c.now_us();
        // Every datagram takes the next seq of the one outbound space.
        if let Some((cid, key)) = c.udp_seat.as_ref() {
            if !c.udp_bound && now - c.last_hello_us > HELLO_INTERVAL_US {
                c.out_seq += 1;
                let hello = seal::seal(key, seal::TO_LISTENER, b'H', *cid, c.out_seq as u64, b"");
                let _ = udp.send(&hello);
                c.last_hello_us = now;
            }
            if c.udp_bound && now - c.last_keepalive_us > KEEPALIVE_INTERVAL_US {
                c.out_seq += 1;
                let keep = seal::seal(key, seal::TO_LISTENER, b'K', *cid, c.out_seq as u64, b"");
                let _ = udp.send(&keep);
                c.last_keepalive_us = now;
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_client_alive() -> boolean` — false once the server connection
/// closed; `run_client`'s loop condition.
pub fn n_kernel_client_alive(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_client(&mut stores.engine, |c| c.alive).unwrap_or(false);
    stores.put(stack, v);
}

/// `client_stop()` — the client's own exit: mark the connection dead so
/// `run_client` returns at the top of its next turn.  The GL projector calls
/// it when the WINDOW closes (the loop owner is the connector, so the
/// script needs a way to leave it).
#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_client_stop(stores: &mut Stores, _stack: &mut DbRef) {
    let _ = with_client(&mut stores.engine, |c| c.alive = false);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_client_next_event(stores: &mut Stores, stack: &mut DbRef) {
    let got = with_client(&mut stores.engine, |c| match c.events.pop_front() {
        Some(ev) => {
            c.last = ev;
            true
        }
        None => false,
    })
    .unwrap_or(false);
    stores.put(stack, got);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_client_event_kind(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_client(&mut stores.engine, |c| c.last.kind).unwrap_or(-1);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_client_event_cid() -> integer` — the last event's origin: `0` =
/// the server, `-1` = a local `post` (window input).  Connector events were
/// all server-origin before `post` existed; the cid keeps them apart.
pub fn n_kernel_client_event_status(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_client(&mut stores.engine, |c| c.last.status).unwrap_or(0);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_client_event_cid() -> integer`.
pub fn n_kernel_client_event_cid(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_client(&mut stores.engine, |c| c.last.cid).unwrap_or(-1);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// Destination-passing text return — see `n_kernel_event_payload_dest`.
pub fn n_kernel_client_event_payload_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = with_client(&mut stores.engine, |c| c.last.payload.clone()).unwrap_or_default();
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_client_tick_due() -> boolean` — the listener's drift-free rule.
pub fn n_kernel_client_tick_due(stores: &mut Stores, stack: &mut DbRef) {
    let due = with_client(&mut stores.engine, tick_due_client).unwrap_or(false);
    stores.put(stack, due);
}

#[cfg(not(target_arch = "wasm32"))]
fn tick_due_client(c: &mut ClientKernel) -> bool {
    let now = c.now_us();
    if now - c.last_tick_us >= c.tick_interval_us {
        if c.last_tick_us == 0 {
            c.last_tick_us = now;
        } else {
            c.last_tick_us += c.tick_interval_us;
        }
        true
    } else {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// `kernel_client_idle(max_us)` — sleep, capped at the next tick boundary.
pub fn n_kernel_client_idle(stores: &mut Stores, stack: &mut DbRef) {
    let max_us = stores.get::<i64>(stack);
    let sleep_us = with_client(&mut stores.engine, |c| {
        let now = c.now_us();
        let until_tick = if c.last_tick_us == 0 {
            c.tick_interval_us
        } else {
            (c.last_tick_us + c.tick_interval_us - now).max(0)
        };
        max_us.clamp(0, until_tick.max(1))
    })
    .unwrap_or(max_us.max(0));
    std::thread::sleep(Duration::from_micros(sleep_us as u64));
}

#[cfg(not(target_arch = "wasm32"))]
/// `client_send(msg) -> boolean` — class-routed, mirroring the listener's
/// `deliver`: a sync-class message rides a seq-stamped datagram once the
/// path is acked; everything else — and everything before the ack — goes as
/// a masked WS frame.
pub fn n_kernel_client_send(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<Str>(stack).str().to_owned();
    let sync = is_sync_msg(&stores.engine.ctl.sync_ids, &msg);
    let ok = with_client(&mut stores.engine, |c| client_send_impl(c, &msg, sync)).unwrap_or(false);
    stores.put(stack, ok);
}

/// The connector send body, shared by both calling conventions.
#[cfg(not(target_arch = "wasm32"))]
fn client_send_impl(c: &mut ClientKernel, msg: &str, sync: bool) -> bool {
    if !c.alive {
        return false;
    }
    if sync {
        // One counter across BOTH carriers: pre-bind WS sync sends count
        // too, so the first datagram after binding is newer than every
        // ordered-carrier send the server already conflated.
        c.out_seq += 1;
    }
    if sync
        && c.udp_bound
        && let Some(udp) = c.udp.as_ref()
        && let Some((cid, key)) = c.udp_seat.as_ref()
    {
        if msg.len() + seal::OVERHEAD > UDP_MAX_DATAGRAM {
            return false; // state frames must stay small (see the listener)
        }
        let dgram = seal::seal(
            key,
            seal::TO_LISTENER,
            b'S',
            *cid,
            c.out_seq as u64,
            msg.as_bytes(),
        );
        return udp.send(&dgram).is_ok();
    }
    let Some(conn) = c.conn.as_mut() else {
        return false; // local kernel: there is no peer to send to
    };
    if write_frame_masked(conn, 0x1, msg.as_bytes()).is_err() {
        c.alive = false;
        c.udp_bound = false;
        c.events.push_back(Event {
            cid: 0,
            kind: 2,
            payload: String::new(),
            status: 0,
        });
        return false;
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
/// `client_sync_next() -> boolean` — drain the newest unread server state,
/// one slot per call (drain inside `on_tick`: late-latch, the listener rule).
pub fn n_kernel_client_sync_next(stores: &mut Stores, stack: &mut DbRef) {
    let got = with_client(&mut stores.engine, sync_next_client).unwrap_or(false);
    stores.put(stack, got);
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_next_client(c: &mut ClientKernel) -> bool {
    for slot in &mut c.slots {
        if slot.dirty {
            slot.dirty = false;
            c.last_sync = (slot.seq, slot.payload.clone());
            return true;
        }
    }
    false
}

#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_client_sync_seq(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_client(&mut stores.engine, |c| c.last_sync.0).unwrap_or(-1);
    stores.put(stack, v);
}

#[cfg(not(target_arch = "wasm32"))]
/// Destination-passing text return — see `n_kernel_event_payload_dest`.
pub fn n_kernel_client_sync_payload_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = with_client(&mut stores.engine, |c| c.last_sync.1.clone()).unwrap_or_default();
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

#[cfg(not(target_arch = "wasm32"))]
/// `client_udp_bound() -> boolean` — read-only introspection (diagnostics).
pub fn n_kernel_client_udp_bound(stores: &mut Stores, stack: &mut DbRef) {
    let v = with_client(&mut stores.engine, |c| c.udp_bound).unwrap_or(false);
    stores.put(stack, v);
}

/// `kernel_client_frame()` — the per-turn yield point in `run_client`'s loop:
/// a no-op on native (the loop owns its thread), a frame-yield in the browser
/// (the tab must return to the event loop every turn).  Lives in the SHARED
/// lib source so scripts never see the difference.
pub fn n_kernel_client_frame(_stores: &mut Stores, _stack: &mut DbRef) {}

/// `default_host() -> text` — the host a client should connect to when the
/// script doesn't say: `LOFT_HOST` env, else loopback.  The browser variant
/// returns the page's serving origin (the cabinet).  Destination-passing.
pub fn n_kernel_default_host_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = std::env::var("LOFT_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

// ── Debug control channel (transport half) ──────────────────────────────────
//
// `D!:` frames from a LOOPBACK peer (gated on LOFT_DEBUG_CONTROL=1) drive
// the debugger loop: breakpoints, frame eval, resume, reload-now, rebuild,
// swap.  THIS module is transport only — semantics (the parked State, the
// pause loop) live in live_dispatch, reached through `live_control` (the
// mailbox and the handlers the live tier installs).  Replies are plain text
// frames to the requesting client; `D:hit` notifications go to the client
// that set the breakpoint.

#[cfg(not(target_arch = "wasm32"))]
fn debug_control_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LOFT_DEBUG_CONTROL").is_ok_and(|v| v == "1"))
}

/// Send a control reply/notification to `cid` (no-op for -1 / dead conns).
/// Role-routed: on a LISTENER process `cid` is a kernel client; on a
/// CONNECTOR process it is a control-conn slot (a process is one role).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn debug_send(e: &mut EngineCx, cid: i64, msg: &str) {
    if cid < 0 {
        return;
    }
    if with_kernel(e, |k| deliver(k, cid as usize, msg, false)).is_some() {
        return;
    }
    let _ = with_client(e, |c| {
        if let Some(Some(stream)) = c.ctl_conns.get_mut(cid as usize) {
            let _ = write_frame(stream, 1, msg.as_bytes());
        }
    });
}

/// The mechanics-only mini-pump for the pause loop: accepts, reads frames
/// (control frames are handled en route; game events QUEUE for after the
/// resume), answers keepalives.  Never dispatches meaning.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn debug_pump(e: &mut EngineCx) {
    let _ = with_kernel_ctl(e, pump_kernel);
    let _ = with_client_ctl(e, pump_client); // incl. the client's control endpoint
}

#[cfg(not(target_arch = "wasm32"))]
fn handle_debug_control(k: &mut Kernel, ctl: &mut EngineCtl, cid: usize, cmd: &str) {
    if !debug_control_enabled() {
        return; // not a debug host: the frame is silently dropped
    }
    let cmd = cmd.trim();

    // A debug CLIENT (a game peer that opted into `--debug=<name>`)
    // registers its name, so an agent can address it by name.  From ANY peer.
    if let Some(name) = cmd.strip_prefix("iam ") {
        let name = name.trim().to_string();
        k.debug_names.insert(cid, name.clone());
        let _ = deliver(k, cid, &format!("D:registered {name}"), false);
        return;
    }
    // A debug CLIENT relays a `D:` reply back to the agent that
    // sent the outstanding forwarded command.
    if let Some(msg) = cmd.strip_prefix("reply ") {
        if let Some(&agent) = k.debug_relay.get(&cid) {
            let _ = deliver(k, agent, msg.trim(), false);
        }
        return;
    }

    // Everything else is an AGENT command — trusted, so LOOPBACK-gated.  A loopback peer
    // is not enough: any site a browser on this machine has open connects from loopback,
    // and names itself in its `Origin`.
    let loopback = k.conns[cid]
        .as_ref()
        .and_then(|c| c.peer_addr().ok())
        .is_some_and(|a| a.ip().is_loopback());
    // `@C172` — and one whose opening request named this run's token: another account on
    // this machine connects from loopback too.
    if !loopback || k.foreign_pages.contains(&cid) || !k.debug_agents.contains(&cid) {
        return;
    }

    // Forward `@<name>:<inner>` to the named client's socket and
    // remember the reply route (client → this agent).  The client applies the
    // `D!:<inner>` frame over its own host_input pump and answers with `D!:reply`.
    if let Some(rest) = cmd.strip_prefix('@')
        && let Some((name, inner)) = rest.split_once(':')
    {
        let client = k
            .debug_names
            .iter()
            .find(|(_, n)| n.as_str() == name)
            .map(|(&slot, _)| slot);
        match client {
            Some(client_cid) => {
                k.debug_relay.insert(client_cid, cid);
                let framed = format!("D!:{}", inner.trim());
                let sent = k
                    .conns
                    .get_mut(client_cid)
                    .and_then(|c| c.as_mut())
                    .is_some_and(|conn| write_frame(conn, 1, framed.as_bytes()).is_ok());
                let verdict = if sent { "relayed" } else { "unreachable" };
                let _ = deliver(k, cid, &format!("D:{verdict} {name}"), false);
            }
            None => {
                let _ = deliver(k, cid, &format!("D:err no debug client {name}"), false);
            }
        }
        return;
    }

    // Local (THIS server's own interpreter) debug — the server-authoritative path.
    if let Some(msg) = debug_cmd_dispatch(ctl, cid as i64, cmd) {
        let _ = deliver(k, cid, &msg, false);
    }
    if QUIT_AFTER_REPLY.load(std::sync::atomic::Ordering::Relaxed) {
        if let Some(Some(stream)) = k.conns.get_mut(cid) {
            read_before_the_end(stream);
        }
        std::process::exit(0);
    }
}

/// Set by the `quit` command; the reply writers exit after flushing.
#[cfg(not(target_arch = "wasm32"))]
static QUIT_AFTER_REPLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The PROCESS-AGNOSTIC debug command core, shared by both roles (the
/// listener's game-port channel and the connector's loopback endpoint).
/// `cid` is the role-routed reply id (see `debug_send`).  Returns the
/// immediate reply; mailbox-routed commands (eval/resume/reload) answer
/// later through the pause loop.
#[cfg(not(target_arch = "wasm32"))]
fn debug_cmd_dispatch(ctl: &mut EngineCtl, cid: i64, cmd: &str) -> Option<String> {
    let reply: Option<String> = match cmd.split_once(' ').map_or((cmd, ""), |(a, b)| (a, b)) {
        ("bp", name) if !name.is_empty() => {
            let ok = crate::live_control::debug_set_bp(ctl, name, cid);
            Some(format!("D:{} bp {name}", if ok { "ok" } else { "err" }))
        }
        ("flip", rest) => {
            let (name, on) = rest.split_once(' ').unwrap_or((rest, "1"));
            let ok = crate::live_control::set_flip(ctl, name, on != "0");
            Some(format!("D:flip {ok}"))
        }
        ("eval", name) if !name.is_empty() => {
            crate::live_control::debug_mailbox_push(
                &mut ctl.debug,
                crate::live_control::DebugCmd::Eval(name.to_string(), cid),
            );
            None // answered by the pause loop
        }
        ("resume", _) => {
            crate::live_control::debug_mailbox_push(
                &mut ctl.debug,
                crate::live_control::DebugCmd::Resume(cid),
            );
            None
        }
        ("reload", _) => {
            crate::live_control::debug_mailbox_push(
                &mut ctl.debug,
                crate::live_control::DebugCmd::Reload(cid),
            );
            None
        }
        ("apply", _) => {
            // The editor's Apply: the saved edits land at the live tier's next poll (held
            // under `LOFT_LIVE_RELOAD=hold`, so nothing a save wrote ran ahead of it).
            crate::live_control::request_apply();
            Some("D:apply queued".to_string())
        }
        ("rebuild", tier) => {
            // `rebuild fast` builds the shipped tier (`--ship`), the one `swap fast` takes.
            let ok = crate::live_rebuild::n_rebuild_start_ctl(
                &mut ctl.rebuild,
                ctl.world_layout.as_deref(),
                tier == "fast",
            );
            Some(format!(
                "D:rebuild {}",
                if ok { "started" } else { "refused" }
            ))
        }
        ("rebuild?", _) => {
            let status = crate::live_rebuild::rebuild_status_ctl(
                &mut ctl.rebuild,
                ctl.world_layout.as_deref(),
            );
            // A failed build says why, so the editor shows it beside the build it refused.
            Some(if status == 3 {
                format!(
                    "D:rebuild 3 {}",
                    crate::live_rebuild::rebuild_failure_ctl(&ctl.rebuild)
                )
            } else {
                format!("D:rebuild {status}")
            })
        }
        ("swap", artifact) => {
            // `auto` keeps the tier (an interpreted host swaps into the program interpreted
            // again), `fast` swaps into the rebuilt binary at full speed, `dev` stays on the
            // interpreter; a path names the binary.  The rebuilt artifact is the target of all
            // three: it is the check that the edit compiles.
            let target = if matches!(artifact, "" | "auto" | "fast" | "dev") {
                crate::live_rebuild::rebuild_artifact_ctl(&ctl.rebuild)
            } else {
                artifact.to_string()
            };
            let fast = artifact == "fast";
            if fast
                && !crate::live_rebuild::rebuild_is_ship(
                    &mut ctl.rebuild,
                    ctl.world_layout.as_deref(),
                )
            {
                // The speed a developer measures must be the speed the game ships at.
                eprintln!(
                    "loft-swap: full speed takes the shipped build — `rebuild fast` first, then `swap fast`"
                );
                return Some("D:swap false".to_string());
            }
            ctl.swap_fast = fast;
            let ok = swap_start_impl(ctl, &target);
            if !ok {
                ctl.swap_fast = false;
            }
            Some(format!("D:swap {ok}"))
        }
        ("quit", _) => {
            // The editor's stop for a SWAPPED game (running as an independent process
            // rather than a direct child).
            // The exit happens AFTER the caller flushes this reply — sending
            // here would re-borrow the role cell the caller already holds.
            eprintln!("loft-debug: quit via the control channel");
            QUIT_AFTER_REPLY.store(true, std::sync::atomic::Ordering::Relaxed);
            Some("D:quitting".to_string())
        }
        _ => Some(format!("D:err unknown command {cmd:?}")),
    };
    reply
}

/// One message off the shared input channel, classified.
#[cfg(not(target_arch = "wasm32"))]
pub enum InputFrame {
    /// A `D!:`-tagged DEBUG control frame — already dispatched through
    /// [`debug_cmd_dispatch`]; the payload is its immediate reply (if any) for
    /// the caller to send back out (`loft_host_print` on wasm).
    Debug(Option<String>),
    /// PROGRAM input — hand it to the running program's `host_input()`.
    Program(String),
}

/// Route ONE message off the shared JS→wasm input channel (`inQ`):
/// a `D!:`-tagged frame is a DEBUG control command (stripped + dispatched through
/// the SAME [`debug_cmd_dispatch`] core the TCP channel feeds), anything else is
/// PROGRAM input.  This is the tag that lets debug control and program input ride
/// ONE queue without colliding — the browser debug pump drains `Debug` frames
/// while the program's `host_input()` consumes `Program` messages.  `cid` is the
/// reply route (the debug output channel).
#[cfg(not(target_arch = "wasm32"))]
pub fn route_input_frame(e: &mut EngineCx, cid: i64, msg: &str) -> InputFrame {
    match msg.strip_prefix("D!:") {
        Some(cmd) => InputFrame::Debug(debug_cmd_dispatch(&mut e.ctl, cid, cmd.trim())),
        None => InputFrame::Program(msg.to_string()),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod p98_p33_tests {
    use super::{EngineCx, InputFrame, route_input_frame};

    // Debug control frames and program input share ONE input channel
    // and must not collide: a `D!:`-tagged message routes to `debug_cmd_dispatch`
    // (the shared command core), everything else passes through as program input.
    #[test]
    fn debug_frames_route_off_the_shared_input_channel() {
        // Program input passes straight through, untouched.
        match route_input_frame(&mut EngineCx::default(), 0, "player says: attack") {
            InputFrame::Program(m) => assert_eq!(m, "player says: attack"),
            InputFrame::Debug(_) => panic!("program input was misrouted as a debug frame"),
        }
        // A leading colon / lookalike that is NOT the `D!:` tag stays program input.
        match route_input_frame(&mut EngineCx::default(), 0, "Don't panic") {
            InputFrame::Program(m) => assert_eq!(m, "Don't panic"),
            InputFrame::Debug(_) => panic!("a non-tagged message was misrouted as debug"),
        }
        // A `D!:bp` frame is stripped and reaches `debug_cmd_dispatch`'s `bp` arm,
        // which accepts it (no live world is borrowed here, so it is queued on the
        // debug mailbox to apply once a pause holds the State) → "D:ok". This
        // asserts the ROUTING reached the dispatcher's `bp` arm; the set-breakpoint
        // EFFECT over a live world is debug_cmd_dispatch's own contract.
        match route_input_frame(&mut EngineCx::default(), 0, "D!:bp some_fn") {
            InputFrame::Debug(reply) => assert_eq!(reply.as_deref(), Some("D:ok bp some_fn")),
            InputFrame::Program(_) => panic!("a D!: frame was misrouted as program input"),
        }
        // An unknown command still routes to the dispatcher (proves strip+dispatch,
        // not merely a prefix check that discards the payload).
        match route_input_frame(&mut EngineCx::default(), 0, "D!:frobnicate x") {
            InputFrame::Debug(reply) => {
                assert!(
                    reply.as_deref().unwrap_or("").starts_with("D:err unknown"),
                    "unknown command reached the dispatcher: {reply:?}"
                );
            }
            InputFrame::Program(_) => panic!("unknown D!: command was misrouted"),
        }
    }
}

// ── Native build swap: a new process under a running world ──────────────────
// The OLD process drives: at a frame boundary it snapshots the
// registered world,
// spawns the rebuilt artifact with LOFT_RESUME pointing at the snapshot, and
// KEEPS SERVING (meaning frozen, mechanics alive) until the child touches
// the READY file (= bound via SO_REUSEPORT and serving).  Then it closes its
// sockets and retires; seats reconnect into the new build (bounded gap).
// Rollback is the default: the child dying or timing out un-freezes the old
// build — it never stopped listening.
//
// Bounds (documented in 08-live-build-swap.md): the world is ONE record
// graph named via `swap_world(w)`, handed over as its store's image and
// converted into the new build's types, or as JSON when it shares
// its store; events arriving INSIDE the freeze window die with the old
// process (visible as the connection close).

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
enum SwapPhase {
    #[default]
    Idle,
    Requested(String),
    Waiting {
        child: crate::platform::process::Running,
        ready: std::path::PathBuf,
        snap: std::path::PathBuf,
        deadline: Instant,
    },
    Done,
}

/// The program's background rebuild, and the layout of the world `swap_world` registered, as
/// sidecar text, for the rebuild to check the next instance against (`None` when no world goes
/// over as an image).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn rebuild_parts(
    stores: &mut Stores,
) -> (&mut crate::live_rebuild::RebuildCx, Option<&str>) {
    let ctl = &mut stores.engine.ctl;
    (&mut ctl.rebuild, ctl.world_layout.as_deref())
}

/// Read the world the previous build sent as JSON into `w`, in place.  A value that does not fit
/// this build's types leaves its field at the default and is named.
fn world_from_json(stores: &mut Stores, w: &DbRef, kt: u16, json: &str) {
    if let Some(misfits) = stores.parse(json, kt, w) {
        eprintln!("loft-swap: this build cannot hold part of the world: {misfits}");
    }
    stores.parse_unfilled = None;
}

/// `swap_world(w)` — name the world record: registers it as the snapshot
/// root for future swaps, and — when THIS process is a swap target
/// (`LOFT_RESUME`) — restores the previous build's world INTO it, in
/// place, so every alias (main's var, the handler captures) sees the
/// restored state.  Returns true iff a restore happened.
#[cfg(not(target_arch = "wasm32"))]
fn swap_world_impl(stores: &mut Stores, w: DbRef) -> bool {
    let kt = stores.allocations[w.store_nr as usize].known_type;
    if kt == u16::MAX {
        eprintln!("loft-swap: swap_world got a record with no known type; swaps disabled");
        return false;
    }
    stores.engine.ctl.world_root = Some((w, kt));
    // The layout a live rebuild checks the next instance against.  Only a
    // world that is its store's root goes over as an image; one that shares its store goes
    // over as JSON and is not checked.
    let layout = (stores.allocations[w.store_nr as usize].known_type == kt).then(|| {
        crate::schema_sidecar::LayoutIdentity::of_store(stores, w.store_nr, kt).to_sidecar()
    });
    // An editor that runs this game (`loft --serve`) reads the layout to warn, on save, about
    // a change the next build could not carry the world across.  The first line names this
    // process, so a layout left behind by a game that has ended is never read.
    if let Ok(out) = std::env::var("LOFT_WORLD_LAYOUT_OUT")
        && let Some(text) = &layout
    {
        let _ = crate::file_access::write(
            &out,
            format!("loft-world pid={}\n{text}", std::process::id()),
        );
    }
    stores.engine.ctl.world_layout = layout;
    let Ok(snap_path) = std::env::var("LOFT_RESUME") else {
        return false;
    };
    // A world handed over as a store image loads through the converter: the
    // same layout reads raw, an older one converts in place, references and
    // keyed collections included.  A change the converter refuses ends THIS build before it
    // serves, which the old build reads as a failed swap and keeps serving.
    if crate::file_access::has_extension(snap_path.as_str(), "store") {
        if stores.load_path(w.store_nr, std::path::Path::new(&snap_path)) {
            eprintln!("loft-swap: world restored from {snap_path}");
            return true;
        }
        eprintln!(
            "loft-swap: this build cannot take over the running world (the reason is above); \
             the running build keeps serving"
        );
        std::process::exit(1);
    }
    let Ok(json) = crate::file_access::read_to_string(&snap_path) else {
        eprintln!("loft-swap: LOFT_RESUME set but {snap_path} unreadable; starting fresh");
        return false;
    };
    world_from_json(stores, &w, kt, &json);
    eprintln!("loft-swap: world restored from {snap_path}");
    true
}

/// Write the world `w` (of type `kt`) for the next build to resume, and answer the file.
///
/// When `w` is the root of its own store, the whole store goes over as an
/// image with its layout sidecar (`Stores::write_store_snapshot`), which the next build loads
/// through the converter: hashes, sorted collections and references survive, and a changed
/// struct converts.  A world that shares its store with something else goes over as JSON,
/// read back by field name.  `LOFT_NO_SWAP_IMAGE=1`
/// sends every world as JSON: the first bisect step for a swap that loses or misreads data.
#[cfg(not(target_arch = "wasm32"))]
fn write_world_snapshot(
    stores: &mut Stores,
    w: DbRef,
    kt: u16,
    base: &std::path::Path,
) -> Option<std::path::PathBuf> {
    #[cfg(feature = "mmap")]
    {
        let own_store = stores.allocations[w.store_nr as usize].known_type == kt;
        if own_store && std::env::var_os("LOFT_NO_SWAP_IMAGE").is_none() {
            let snap = crate::file_access::with_extension(base, "snap.store");
            match stores.write_store_snapshot(w.store_nr, &snap) {
                Ok(()) => return Some(snap),
                Err(why) => eprintln!("loft-swap: the world goes over as JSON ({why})"),
            }
        }
    }
    let mut json = String::new();
    stores.show_json(&mut json, &w, kt, false);
    let snap = crate::file_access::with_extension(base, "snap.json");
    crate::file_access::write(&snap, &json).ok()?;
    Some(snap)
}

/// Remove a world snapshot, with the layout sidecar a store image has beside it.
#[cfg(not(target_arch = "wasm32"))]
fn remove_world_snapshot(snap: &std::path::Path) {
    let _ = crate::file_access::remove_file(snap);
    let _ = crate::file_access::remove_file(crate::schema_sidecar::dschema_path(snap));
}

/// `swap_start(artifact)` — request a swap to the given binary (normally
/// `rebuild_artifact()`).  The run loop acts at the next frame boundary.
#[cfg(not(target_arch = "wasm32"))]
fn swap_start_impl(ctl: &mut EngineCtl, artifact: &str) -> bool {
    if artifact.is_empty() || !crate::file_access::exists(artifact) {
        eprintln!("loft-swap: no such artifact `{artifact}` — swap refused");
        return false;
    }
    if !matches!(ctl.swap, SwapPhase::Idle) {
        eprintln!("loft-swap: a swap is already in progress");
        return false;
    }
    ctl.swap = SwapPhase::Requested(artifact.to_string());
    true
}

/// The process a swap boots, and how it is named in the log: an interpreted host hands its world
/// to the same program interpreted again, so the session keeps its debugger, unless the swap is
/// `fast` (the shipped build, at the speed the game ships at); a compiled host to the rebuilt
/// binary.  The live variables go with it, so it can rebuild in turn, and a build at full speed
/// carries `LOFT_LIVE_SHIP=1` so its own rebuilds stay shipped.
#[cfg(not(target_arch = "wasm32"))]
fn swap_successor(artifact: &str, fast: bool) -> (crate::platform::process::Spawn, String) {
    use crate::platform::process::{Program, Spawn};
    let (mut successor, booting) =
        if !fast && let Some(argv) = crate::live_rebuild::interpreted_successor() {
            let mut s = Spawn::new(Program::os(&argv[0]));
            for a in &argv[1..] {
                s.push_arg(a);
            }
            let src = argv.last().cloned().unwrap_or_default();
            (s, format!("{src} on the interpreter"))
        } else {
            (Spawn::new(Program::os(artifact)), artifact.to_string())
        };
    for (name, value) in crate::live_rebuild::live_env_for_successor() {
        successor.push_env(name, value);
    }
    // `@C172` — the next build answers the token this one's agents hold.
    if let Some(t) = crate::debug_token::token() {
        successor.push_env("LOFT_DEBUG_TOKEN", t);
    }
    let successor = if fast {
        successor.env("LOFT_LIVE_SHIP", "1")
    } else {
        successor.env_remove("LOFT_LIVE_SHIP")
    };
    (successor, booting)
}

/// The per-turn swap step `run()` drives: 0 = serve normally, 1 = FROZEN
/// (mechanics only — pump runs, meaning waits), 2 = handed over (run
/// returns; this process retires).  All failure paths roll back to 0.
#[cfg(not(target_arch = "wasm32"))]
fn swap_step_impl(stores: &mut Stores) -> i64 {
    let mut sw = std::mem::take(&mut stores.engine.ctl.swap);
    let step = swap_step_on(stores, &mut sw);
    stores.engine.ctl.swap = sw;
    step
}

/// [`swap_step_impl`] on the swap phase `sw`, taken out of the engine context while the step
/// writes the world's snapshot through `stores`.
#[cfg(not(target_arch = "wasm32"))]
fn swap_step_on(stores: &mut Stores, sw: &mut SwapPhase) -> i64 {
    {
        match &mut *sw {
            SwapPhase::Idle => 0,
            SwapPhase::Done => 2,
            SwapPhase::Requested(artifact) => {
                let artifact = artifact.clone();
                let Some((w, kt)) = stores.engine.ctl.world_root else {
                    eprintln!("loft-swap: rolled back (no swap_world registered)");
                    *sw = SwapPhase::Idle;
                    return 0;
                };
                // The frame boundary: meaning is frozen from here on, so
                // this snapshot is THE world state the new build resumes.
                let base = crate::platform::scratch_dir()
                    .join(format!("loft_swap_{}", std::process::id()));
                let ready = crate::file_access::with_extension(&base, "ready");
                let _ = crate::file_access::remove_file(&ready);
                let Some(snap) = write_world_snapshot(stores, w, kt, &base) else {
                    eprintln!("loft-swap: rolled back (cannot write snapshot)");
                    *sw = SwapPhase::Idle;
                    return 0;
                };
                use crate::platform::process::Tree;
                let fast = std::mem::take(&mut stores.engine.ctl.swap_fast);
                let (successor, booting) = swap_successor(&artifact, fast);
                let spawned = successor
                    .env("LOFT_RESUME", &snap)
                    .env("LOFT_SWAP_READY", &ready)
                    // Dispatch reset: the new process runs the edited program, so a
                    // startup flip of the old one must not carry over.
                    .env_remove("LOFT_FLIP_FNS")
                    .stdin(std::process::Stdio::null())
                    // The new build is a HANDOVER TARGET, not part of this
                    // process tree: it must survive the old chain's exit and any
                    // stop aimed at the retiring driver hierarchy (probe-caught: a
                    // group signal reaped the new server after a clean handover).
                    .tree(Tree::Detached)
                    .start();
                match spawned {
                    Ok(child) => {
                        eprintln!("loft-swap: booting {booting} (meaning frozen)");
                        *sw = SwapPhase::Waiting {
                            child,
                            ready,
                            snap,
                            deadline: Instant::now() + std::time::Duration::from_secs(15),
                        };
                        1
                    }
                    Err(e) => {
                        eprintln!("loft-swap: rolled back (cannot spawn {booting}: {e})");
                        remove_world_snapshot(&snap);
                        *sw = SwapPhase::Idle;
                        0
                    }
                }
            }
            SwapPhase::Waiting {
                child,
                ready,
                snap,
                deadline,
            } => {
                if crate::file_access::exists(&*ready) {
                    // The new build is serving: hand over.  Dropping the
                    // Kernel closes the listener, the UDP socket and every
                    // connection — seats reconnect into the new process.
                    eprintln!("loft-swap: handing over — this build retires");
                    remove_world_snapshot(&*snap);
                    let _ = crate::file_access::remove_file(&*ready);
                    *sw = SwapPhase::Done;
                    stores.engine.kernel = None;
                    return 2;
                }
                if !child.alive() {
                    let status = child
                        .finish()
                        .map_or_else(|e| e.to_string(), |s| s.to_string());
                    eprintln!("loft-swap: rolled back (new build exited {status} before serving)");
                    remove_world_snapshot(&*snap);
                    let _ = crate::file_access::remove_file(&*ready);
                    *sw = SwapPhase::Idle;
                    return 0;
                }
                if Instant::now() > *deadline {
                    eprintln!("loft-swap: rolled back (new build never became ready)");
                    let _ = child.stop_tree();
                    remove_world_snapshot(&*snap);
                    let _ = crate::file_access::remove_file(&*ready);
                    *sw = SwapPhase::Idle;
                    return 0;
                }
                1
            }
        }
    }
}

/// `swap_world(w: reference) -> boolean` (stack native).
#[cfg(not(target_arch = "wasm32"))]
pub fn n_swap_world(stores: &mut Stores, stack: &mut DbRef) {
    let w = stores.get::<DbRef>(stack);
    let resumed = swap_world_impl(stores, w);
    stores.put(stack, resumed);
}

/// `swap_start(artifact: text) -> boolean` (stack native).
#[cfg(not(target_arch = "wasm32"))]
pub fn n_swap_start(stores: &mut Stores, stack: &mut DbRef) {
    let artifact = stores.get::<Str>(stack).str().to_owned();
    let ok = swap_start_impl(&mut stores.engine.ctl, &artifact);
    stores.put(stack, ok);
}

/// `kernel_swap_step() -> integer` (stack native; run()'s per-turn driver).
#[cfg(not(target_arch = "wasm32"))]
pub fn n_kernel_swap_step(stores: &mut Stores, stack: &mut DbRef) {
    let phase = swap_step_impl(stores);
    stores.put(stack, phase);
}

/// `swap_retired() -> boolean` — did THIS process hand its world to a new
/// build?  A loop wrapper (the projector's reconnect-on-drop) must
/// distinguish "the server vanished" (reconnect) from "I retired" (exit):
/// both return from `run_client`, and the swap phase is sticky by design.
#[cfg(not(target_arch = "wasm32"))]
pub fn n_swap_retired(stores: &mut Stores, stack: &mut DbRef) {
    let v = matches!(stores.engine.ctl.swap, SwapPhase::Done);
    stores.put(stack, v);
}

// ── Browser kernel — the same loft script on a phone ────────────────────────
//
// The connector role rebuilt on what the browser already provides: the
// `host_ws_*` bridge as the pump, the event loop as the idle (via the
// frame-yield contract), `time_ticks` as the tick grid.  The pure machinery
// above (conflation, the wire-schema table, the queues) is THE SAME CODE —
// one implementation, two targets, so the never-fork rule holds by
// construction.  Registered under the SAME `n_kernel_*` symbols
// (`native.rs::KERNEL_FUNCTIONS_WASM`), so `lib/engine_host`'s loft source
// — and every script over it — is shared verbatim.
#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
pub mod browser {
    use super::*;
    use crate::wasm::{
        host_origin_host, host_time_ticks, host_ws_closed, host_ws_connect, host_ws_last_message,
        host_ws_ready, host_ws_recv, host_ws_send,
    };

    pub(crate) struct BrowserClient {
        ws: i32,
        alive: bool,
        /// The async half of "connect blocks until upgraded": kind-0 fires
        /// and the outbox flushes only once the socket reports open.
        opened: bool,
        /// `host:port` as `run_client` names the server it could not reach.
        peer: String,
        outbox: Vec<String>,
        events: VecDeque<Event>,
        last: Event,
        slots: Vec<SyncSlot>,
        last_sync: (i64, String),
        out_seq: i64,
        tick_interval_us: i64,
        last_tick_us: i64,
    }

    fn with_client<R>(e: &mut EngineCx, f: impl FnOnce(&mut BrowserClient) -> R) -> Option<R> {
        e.browser.as_mut().map(f)
    }

    /// `swap_world(w)` in the browser: register the world as
    /// the page's snapshot root, and when the PAGE staged a snapshot (the
    /// swap target's boot), restore it INTO `w` in place — the same
    /// in-place-restore contract as the native LOFT_RESUME leg.
    pub fn n_swap_world(stores: &mut Stores, stack: &mut DbRef) {
        let w = stores.get::<DbRef>(stack);
        let kt = stores.allocations[w.store_nr as usize].known_type;
        if kt == u16::MAX {
            eprintln!("loft-swap: swap_world got a record with no known type; swaps disabled");
            stores.put(stack, false);
            return;
        }
        stores.engine.ctl.world_root = Some((w, kt));
        let resumed = match stores.engine.ctl.swap_stage.take() {
            // A world handed over as a store image loads through the
            // converter, as the native swap's does.  The page checked this build against the
            // world before it disposed the old one (`Game::swap_check`), so a refusal here is
            // unexpected; it is reported and the run starts fresh.
            Some(snap) if snap.starts_with(crate::wasm::SWAP_IMAGE_MARKER) => {
                let mut lines = snap.lines().skip(1);
                let sidecar = String::from_utf8(crate::base64::decode(lines.next().unwrap_or("")))
                    .unwrap_or_default();
                let image = crate::base64::decode(lines.next().unwrap_or(""));
                stores.load_world_image(
                    w.store_nr,
                    &sidecar,
                    &image,
                    "the running world",
                    "swap_world",
                )
            }
            Some(json) => {
                super::world_from_json(stores, &w, kt, &json);
                true
            }
            None => false,
        };
        stores.put(stack, resumed);
    }

    /// Browser builds cannot self-swap (the PAGE drives the swap) — a
    /// script's `swap_start` is a warned no-op, never a halt.
    pub fn n_swap_start(stores: &mut Stores, stack: &mut DbRef) {
        let _artifact = stores.get::<Str>(stack).str().to_owned();
        eprintln!("loft-swap: swap_start is page-driven in a browser; ignored");
        stores.put(stack, false);
    }

    /// `kernel_swap_step() -> integer` in the browser: always 0, "run normally".
    ///
    /// The shared `client_loop` calls this EVERY turn, so it is not optional the way the
    /// swap surface looks from outside — and it was the one `n_kernel_*` the browser kernel
    /// never registered, which turned every `run_client` page into a panic the moment its
    /// loop began (loft#1189).  Nothing saw it because the committed bundle predated the
    /// call.
    ///
    /// Zero is the honest answer rather than a placeholder: the browser swap is PAGE-driven
    /// — `n_swap_start` above refuses, so this build can never enter the frozen (1) or
    /// handed-over (2) phases the native driver reports.  The page boots a new instance and
    /// discards this one; the loft program inside never observes the handover.
    pub fn n_kernel_swap_step(stores: &mut Stores, stack: &mut DbRef) {
        stores.put(stack, 0_i64);
    }

    /// `swap_retired() -> boolean` in the browser: always false, for the same reason.
    ///
    /// A reconnect wrapper asks this to tell "the server vanished, redial" from "I retired
    /// after a swap, exit".  A page never takes the second exit, so the answer that keeps a
    /// wrapper redialling is the correct one.
    pub fn n_swap_retired(stores: &mut Stores, stack: &mut DbRef) {
        stores.put(stack, false);
    }

    /// `post(msg) -> boolean` — the local-event enqueue in the browser:
    /// touch/key input becomes an events-class message on the client queue
    /// (`cid: -1` = local origin).  False = no client kernel is booted.
    pub fn n_kernel_post(stores: &mut Stores, stack: &mut DbRef) {
        let msg = stores.get::<Str>(stack).str().to_owned();
        let ok = with_client(&mut stores.engine, |c| {
            c.events.push_back(Event {
                cid: -1,
                kind: 1,
                payload: msg.clone(),
                status: 0,
            });
        })
        .is_some();
        stores.put(stack, ok);
    }

    /// The listener loop's per-turn yield — same browser contract as
    /// `n_kernel_client_frame` (a browser listener doesn't exist today, but
    /// the shared lib source calls it; honest yield either way).
    pub fn n_kernel_frame(stores: &mut Stores, _stack: &mut DbRef) {
        stores.frame_yield = true;
    }

    /// `kernel_local(tick_interval_us) -> boolean` — the transportless client
    /// kernel in the browser: a windowed (canvas) host with no server.  No
    /// WebSocket (`ws: -1`, guarded in pump/send); `opened` so nothing waits
    /// on a handshake that never comes.
    pub fn n_kernel_local(stores: &mut Stores, stack: &mut DbRef) {
        let tick_us = stores.get::<i64>(stack);
        {
            stores.engine.browser = Some(BrowserClient {
                ws: -1,
                alive: true,
                opened: true,
                peer: String::new(),
                outbox: Vec::new(),
                events: VecDeque::new(),
                last: Event {
                    cid: -1,
                    kind: -1,
                    payload: String::new(),
                    status: 0,
                },
                slots: Vec::new(),
                last_sync: (-1, String::new()),
                out_seq: 0,
                tick_interval_us: tick_us.max(1),
                last_tick_us: 0,
            });
        }
        stores.put(stack, true);
    }

    /// `kernel_connect(host, port, tick_interval_us) -> boolean` — open the
    /// browser WebSocket (async; the pump completes the handshake contract).
    pub fn n_kernel_connect(stores: &mut Stores, stack: &mut DbRef) {
        let tick_us = stores.get::<i64>(stack);
        let port = stores.get::<i64>(stack);
        let host = stores.get::<Str>(stack).str().to_owned();
        let ws = host_ws_connect(&format!("ws://{host}:{port}/ws"));
        let ok = ws >= 0;
        if ok {
            {
                stores.engine.browser = Some(BrowserClient {
                    ws,
                    alive: true,
                    opened: false,
                    peer: format!("{host}:{port}"),
                    outbox: Vec::new(),
                    events: VecDeque::new(),
                    last: Event {
                        cid: -1,
                        kind: -1,
                        payload: String::new(),
                        status: 0,
                    },
                    slots: Vec::new(),
                    last_sync: (-1, String::new()),
                    out_seq: 0,
                    tick_interval_us: tick_us.max(1),
                    last_tick_us: 0,
                });
            }
        }
        stores.put(stack, ok);
    }

    /// `kernel_client_pump() -> integer` — drain browser-queued frames into
    /// the SAME machinery the native connector uses; fire kind-0 + flush the
    /// outbox once the socket opens, and kind-2 once it has closed.
    pub fn n_kernel_client_pump(stores: &mut Stores, stack: &mut DbRef) {
        let EngineCx { browser, ctl, .. } = &mut stores.engine;
        let n = browser
            .as_mut()
            .map(|c| {
                let mut added = 0i64;
                if !c.opened && host_ws_ready(c.ws) {
                    c.opened = true;
                    c.events.push_back(Event {
                        cid: 0,
                        kind: 0,
                        payload: String::new(),
                        status: 0,
                    });
                    added += 1;
                    for msg in std::mem::take(&mut c.outbox) {
                        let _ = host_ws_send(c.ws, &msg, false);
                    }
                }
                while c.alive && c.ws >= 0 && host_ws_recv(c.ws) == 1 {
                    let payload = host_ws_last_message();
                    // Keyframes ride `S:`-framed reliable frames for BOUND peers
                    // only — a browser is never bound, but parse defensively.
                    if let Some(rest) = payload.strip_prefix("S:")
                        && let Some((seq_s, body)) = rest.split_once(':')
                        && let Ok(seq) = seq_s.parse::<i64>()
                    {
                        conflate_slot(&ctl.sync_ids, &mut c.slots, seq, body);
                        continue;
                    }
                    if is_sync_msg(&ctl.sync_ids, &payload) {
                        conflate_ws(&ctl.sync_ids, &mut c.slots, &payload);
                        continue;
                    }
                    c.events.push_back(Event {
                        cid: 0,
                        kind: 1,
                        payload,
                        status: 0,
                    });
                    added += 1;
                }
                // The socket closed without ever opening: no server answered.  A native
                // connect answers false there, and `run_client` says so and returns with no
                // event and no tick.  A script must not be able to tell the two kernels
                // apart, so this says the same line (`run_client` in
                // `lib/engine_host/src/engine_host.loft`) and ends the loop with nothing
                // queued.
                if c.alive && !c.opened && c.ws >= 0 && host_ws_closed(c.ws) {
                    c.alive = false;
                    if let Some(out) = stores.output.as_mut() {
                        out.push_str(&format!("engine_host: cannot connect to {}\n", c.peer));
                    }
                }
                // The server connection closed: what it sent before closing is queued
                // above, the kind-2 event follows it, and `run_client` returns after this
                // turn has delivered both — the native connector's `FrameRead::Closed`.
                // A local kernel has no socket (`ws` is -1) and nothing to lose.
                if c.alive && c.opened && c.ws >= 0 && !host_ws_ready(c.ws) {
                    c.alive = false;
                    c.events.push_back(Event {
                        cid: 0,
                        kind: 2,
                        payload: String::new(),
                        status: 0,
                    });
                    added += 1;
                }
                added
            })
            .unwrap_or(0);
        stores.put(stack, n);
    }

    pub fn n_kernel_client_alive(stores: &mut Stores, stack: &mut DbRef) {
        let v = with_client(&mut stores.engine, |c| c.alive).unwrap_or(false);
        stores.put(stack, v);
    }

    /// `client_stop()` — mirror of the native connector's exit surface.
    pub fn n_kernel_client_stop(stores: &mut Stores, _stack: &mut DbRef) {
        let _ = with_client(&mut stores.engine, |c| c.alive = false);
    }

    pub fn n_kernel_client_next_event(stores: &mut Stores, stack: &mut DbRef) {
        let got = with_client(&mut stores.engine, |c| match c.events.pop_front() {
            Some(ev) => {
                c.last = ev;
                true
            }
            None => false,
        })
        .unwrap_or(false);
        stores.put(stack, got);
    }

    pub fn n_kernel_client_event_kind(stores: &mut Stores, stack: &mut DbRef) {
        let v = with_client(&mut stores.engine, |c| c.last.kind).unwrap_or(-1);
        stores.put(stack, v);
    }

    /// Status of the last event (kind-3 http completions carry it; `0` otherwise).
    pub fn n_kernel_client_event_status(stores: &mut Stores, stack: &mut DbRef) {
        let v = with_client(&mut stores.engine, |c| c.last.status).unwrap_or(0);
        stores.put(stack, v);
    }

    /// Origin of the last event: `0` = the server, `-1` = a local `post`.
    pub fn n_kernel_client_event_cid(stores: &mut Stores, stack: &mut DbRef) {
        let v = with_client(&mut stores.engine, |c| c.last.cid).unwrap_or(-1);
        stores.put(stack, v);
    }

    pub fn n_kernel_client_event_payload_dest(stores: &mut Stores, stack: &mut DbRef) {
        let dest = stores.get::<DbRef>(stack);
        let v = with_client(&mut stores.engine, |c| c.last.payload.clone()).unwrap_or_default();
        stores
            .store_mut(&dest)
            .addr_mut::<String>(dest.rec, dest.pos)
            .push_str(&v);
    }

    /// Drift-free tick on the bridge clock (µs via `time_ticks`).
    ///
    /// Never before the connection is up: a native connect has answered before
    /// `run_client`'s loop takes its first turn, so a script's `on_tick` does not run
    /// ahead of its kind-0 event, and not at all when no server answered.
    pub fn n_kernel_client_tick_due(stores: &mut Stores, stack: &mut DbRef) {
        let due = with_client(&mut stores.engine, |c| {
            if !c.opened {
                return false;
            }
            let now = host_time_ticks();
            if now - c.last_tick_us >= c.tick_interval_us {
                if c.last_tick_us == 0 {
                    c.last_tick_us = now;
                } else {
                    c.last_tick_us += c.tick_interval_us;
                }
                true
            } else {
                false
            }
        })
        .unwrap_or(false);
        stores.put(stack, due);
    }

    /// `kernel_client_idle(max_us)` — a no-op in the browser: the event loop
    /// IS the idle (the per-turn frame yield returns control to it).
    pub fn n_kernel_client_idle(stores: &mut Stores, stack: &mut DbRef) {
        let _ = stores.get::<i64>(stack);
    }

    /// `client_send(msg)` — everything rides the WebSocket (a browser cannot
    /// UDP); sync sends still count the shared seq space (carrier symmetry).
    pub fn n_kernel_client_send(stores: &mut Stores, stack: &mut DbRef) {
        let msg = stores.get::<Str>(stack).str().to_owned();
        let sync = is_sync_msg(&stores.engine.ctl.sync_ids, &msg);
        let ok = with_client(&mut stores.engine, |c| {
            if !c.alive {
                return false;
            }
            if sync {
                c.out_seq += 1;
            }
            if c.ws < 0 {
                return false; // local kernel: there is no peer to send to
            }
            if !c.opened {
                c.outbox.push(msg.clone());
                return true; // queued; flushed on open (ordered carrier)
            }
            host_ws_send(c.ws, &msg, false) == 1
        })
        .unwrap_or(false);
        stores.put(stack, ok);
    }

    pub fn n_kernel_client_sync_next(stores: &mut Stores, stack: &mut DbRef) {
        let got = with_client(&mut stores.engine, |c| {
            for slot in &mut c.slots {
                if slot.dirty {
                    slot.dirty = false;
                    c.last_sync = (slot.seq, slot.payload.clone());
                    return true;
                }
            }
            false
        })
        .unwrap_or(false);
        stores.put(stack, got);
    }

    pub fn n_kernel_client_sync_seq(stores: &mut Stores, stack: &mut DbRef) {
        let v = with_client(&mut stores.engine, |c| c.last_sync.0).unwrap_or(-1);
        stores.put(stack, v);
    }

    pub fn n_kernel_client_sync_payload_dest(stores: &mut Stores, stack: &mut DbRef) {
        let dest = stores.get::<DbRef>(stack);
        let v = with_client(&mut stores.engine, |c| c.last_sync.1.clone()).unwrap_or_default();
        stores
            .store_mut(&dest)
            .addr_mut::<String>(dest.rec, dest.pos)
            .push_str(&v);
    }

    /// A browser never has a UDP path — the honest stub.
    pub fn n_kernel_client_udp_bound(stores: &mut Stores, stack: &mut DbRef) {
        stores.put(stack, false);
    }

    /// The browser's per-turn yield: hand the tab back to the event loop;
    /// the host resumes the session next animation frame.
    pub fn n_kernel_client_frame(stores: &mut Stores, _stack: &mut DbRef) {
        stores.frame_yield = true;
    }

    /// `default_host()` in the browser = the cabinet that served the page.
    pub fn n_kernel_default_host_dest(stores: &mut Stores, stack: &mut DbRef) {
        let dest = stores.get::<DbRef>(stack);
        let v = host_origin_host();
        stores
            .store_mut(&dest)
            .addr_mut::<String>(dest.rec, dest.pos)
            .push_str(&v);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod message_budget_tests {
    use super::*;

    /// A reader that hands out one byte per call, after a pause.
    struct Trickle(std::time::Duration);

    impl std::io::Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.0);
            buf[0] = b'x';
            Ok(1)
        }
    }

    // Guards the finding written up in doc/security/2026-11-engine-host-frame-deadline.md.
    /// A message has a deadline of its own: fifty bytes arriving 20 ms apart take a second,
    /// and a budget of 100 ms gives up on them, where each single read would have been well
    /// inside any read timeout.  The same fifty bytes arriving at once are read whole.
    #[test]
    fn a_message_that_trickles_in_runs_out_of_budget() {
        let mut buf = [0u8; 50];
        let by = std::time::Instant::now() + std::time::Duration::from_millis(100);
        let mut slow = Trickle(std::time::Duration::from_millis(20));
        let started = std::time::Instant::now();
        assert!(
            !read_exact_by(&mut slow, &mut buf, by),
            "the trickle is given up on"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_millis(600),
            "and not after all fifty bytes: {:?}",
            started.elapsed()
        );
        let mut all: &[u8] = &[7u8; 50];
        let by = std::time::Instant::now() + std::time::Duration::from_secs(5);
        assert!(
            read_exact_by(&mut all, &mut buf, by) && buf == [7u8; 50],
            "bytes that are there are read"
        );
    }
}
