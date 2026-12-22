// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// `@C170`: live edits, breakpoints and the `D!:` debugger run on the interpreter (`--interpret`); the C build has no live tier, so the cells that flipped a compiled function into one (@PLN225 R4) keep their interpreter and C halves only.  The build swap runs on the C (`s5_c_*`), and the rest of the C kernel is c_emit's and c_https's.

// The kernel lifecycle suite is unix-only v1: the swap machinery rides
// SO_REUSEPORT + process groups (killpg cleans the --native grandchildren),
// neither of which Windows has in this shape — the Windows kernel story is
// the WINDOWS.md G-gap set.
// approved exemption: the hot swap (`SO_REUSEPORT` + process-group kill, `pgrep`, `lsof`) has no Windows equivalent; Windows substitute: the kernel cells in `engine_host_http`, `engine_host_udp`, `engine_host_connector`
#![cfg(unix)]

//! @PLN18 phase 01 — the kernel end-to-end: a loft program on
//! `engine_host::run` (the Rust-mechanics loop), driven by a real WebSocket
//! client.  Proves: connect event → handler closure (captures mutating) →
//! broadcast; the drift-free tick fires; multiple round trips on one
//! connection.  State is a STRUCT world (per #314: a bare scalar captured by a
//! reader closure + a writer closure crashes; struct-held state is the correct
//! idiom and works).

use loft::file_access as fa;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

#[path = "common/mod.rs"]
mod common;

/// VM-aware deadline: CI runners are slow and CONTENDED (parallel test
/// binaries + native-build storms) — scale every wait there so timing
/// reflects the machine, not the meaning.
/// Disk-backed scratch for test fixtures.  `std::env::temp_dir()` is a
/// RAM-backed tmpfs on dev boxes (small quota, shared across sessions), and
/// loft's cache-next-to-source rule would put every `--native` fixture's
/// binary cache there too — the disk-quota stall class.  `target/` lives on
/// disk and is cleaned with the build tree.
fn test_tmp() -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    let _ = fa::create_dir_all(&dir);
    dir
}

fn vm_deadline(secs: u64) -> Instant {
    // Stretch the budget when the machine is shared — see `common::deadline_scale`.
    Instant::now() + Duration::from_secs(secs * common::deadline_scale())
}

fn loft_bin() -> PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// Kills the whole PROCESS GROUP: a `--native` run spawns the compiled
/// binary as a grandchild of the loft driver — killing only the child
/// orphans the actual server (probe-caught: a rerun connected to the
/// previous test's orphan and read its counter).
struct Guard(Option<Child>);
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            unsafe {
                libc::killpg(c.id() as i32, libc::SIGKILL);
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// `@C172` — the debug token every child a test debugs is handed (`LOFT_DEBUG_TOKEN`), and that
/// every request below names (`/ws?t=…`), as a launcher hands on its own.
const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef";

// Guards the finding written up in doc/security/2026-11-debug-control-origin.md.
/// Whether an upgrade sent as a browser page of `origin` would send it is answered with
/// anything but `101` — the endpoint must be listening, so a refusal is a refusal.
fn ws_refused_as(port: u16, origin: &str) -> bool {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the endpoint listens");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let req = format!(
        "GET /ws?t=0123456789abcdef0123456789abcdef HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nOrigin: {origin}\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut head = Vec::new();
    let _ = stream.read_to_end(&mut head);
    !String::from_utf8_lossy(&head).contains("101")
}

/// A request target naming a token that is not this run's.
const OTHER_TOKEN: &str = "/ws?t=00000000000000000000000000000000";

/// Whether an upgrade to `target` is answered with anything but `101` (the endpoint listens).
fn ws_refused_target(port: u16, target: &str) -> bool {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the endpoint listens");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let req = format!(
        "GET {target} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut head = Vec::new();
    let _ = stream.read_to_end(&mut head);
    !String::from_utf8_lossy(&head).contains("101")
}

fn ws_connect(port: u16) -> TcpStream {
    ws_connect_target(port, &format!("/ws?t={TEST_TOKEN}"))
}

/// [`ws_connect`] with the request target given: `/ws` names no debug token, a game peer's.
fn ws_connect_target(port: u16, target: &str) -> TcpStream {
    let deadline = vm_deadline(15);
    let stream = loop {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
            break s;
        }
        assert!(Instant::now() < deadline, "kernel never listened on {port}");
        std::thread::sleep(Duration::from_millis(100));
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let req = format!(
        "GET {target} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    (&stream).write_all(req.as_bytes()).unwrap();
    // Read the 101 head to its blank line (unbuffered).
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        (&stream).read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    let head = String::from_utf8_lossy(&head);
    assert!(head.contains("101"), "upgrade accepted: {head}");
    stream
}

fn ws_send(stream: &TcpStream, text: &str) {
    let mask = [0x21u8, 0x43, 0x65, 0x87];
    let bytes = text.as_bytes();
    let mut frame = vec![0x81u8];
    assert!(bytes.len() <= 125);
    frame.push(0x80 | bytes.len() as u8);
    frame.extend_from_slice(&mask);
    frame.extend(bytes.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    let mut s = stream;
    s.write_all(&frame).unwrap();
}

fn ws_recv(stream: &TcpStream) -> String {
    let mut s = stream;
    let mut hdr = [0u8; 2];
    s.read_exact(&mut hdr).unwrap();
    let len = match hdr[1] & 0x7F {
        126 => {
            let mut b = [0u8; 2];
            s.read_exact(&mut b).unwrap();
            u16::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    let mut payload = vec![0u8; len];
    s.read_exact(&mut payload).unwrap();
    String::from_utf8(payload).unwrap()
}

#[test]
fn kernel_event_broadcast_and_ticks() {
    run_kernel_scenario(common::bind_port(18087), true);
}

/// @PLN18 08 scenario S1 — the COMPILED baseline serves the same game:
/// the identical fixture, built `--native` (the kernel natives' typed twins
/// in `codegen_runtime`), must produce the identical transcript.  The first
/// run pays the rustc build (cached by content hash afterwards).
#[test]
fn s1_native_baseline_matches_interpreted() {
    run_kernel_scenario(common::bind_port(18094), false);
}

/// @PLN18 08 scenario S3 — edit a fn under the serving kernel: a good
/// edit (+1 -> +100) applies live — observed as the world counter's STEP
/// changing while the counter itself stays monotone (continuity: no
/// restart, no reset); a broken edit (a real parse ERROR) keeps the +100
/// body serving; a signature change is rejected (call sites embed frame
/// sizes).  Application is asynchronous (the interp loop's op counter), so
/// the leg asserts a step timeline + reload milestones, not raw vectors;
/// the stderr file is the synchronization point for the REJECTED edits.
/// `@C170`: the live edit is the interpreter's; the compiled leg that flipped
/// the fn into the rustc writer's live tier went with the writer (@PLN225 R4).
// @speed 5.2
#[test]
fn s3_live_edit_under_native_baseline() {
    let run = run_s3_scenario(common::bind_port(18098));
    assert!(
        run.stderr.contains("'bump_events' v1 live"),
        "the good edit must reload:\n{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("kept its old body"),
        "the broken edit must be refused:\n{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("changed its signature"),
        "the signature change must be refused:\n{}",
        run.stderr
    );
}

fn s3_fixture(port: u16, bump_decl: &str, bump_stmt: &str) -> String {
    format!(
        r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
{bump_decl} {{
  {bump_stmt}
  w.events
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = bump_events(w);
      engine_host::broadcast("got:{{ev.payload}}#{{n}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
    )
}

/// One ping round trip; returns the counter and asserts it advanced
/// (monotone = the world survived whatever just happened).
fn s3_ping(ws: &TcpStream, last: &mut i64) -> i64 {
    ws_send(ws, "p");
    let r = ws_recv(ws);
    let n: i64 = r
        .rsplit('#')
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or_else(|| panic!("unparseable reply {r:?}"));
    assert!(n > *last, "world counter went backwards: {} -> {n}", *last);
    let step = n - *last;
    *last = n;
    step
}

/// Ping until the counter's step matches `want` (the edit has applied).
fn s3_await_step(ws: &TcpStream, last: &mut i64, want: i64) {
    let deadline = vm_deadline(15);
    loop {
        if s3_ping(ws, last) == want {
            return;
        }
        assert!(Instant::now() < deadline, "step never became {want}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Block until the kernel's stderr contains `needle` — the deterministic
/// sync point for an edit whose only observable is a refusal line.
/// Keeps PINGING while it waits: in the mixed build the reload poll runs
/// inside the dispatch path, so an edit is only examined when the flipped
/// fn is actually called (lazy by construction — an S3 finding; the pings
/// drive it, and stay step-correct on the old body, proving refusal en
/// route).
fn s3_await_stderr(ws: &TcpStream, last: &mut i64, path: &std::path::Path, needle: &str) {
    let deadline = vm_deadline(15);
    loop {
        s3_ping(ws, last);
        if fa::read_to_string(path)
            .unwrap_or_default()
            .contains(needle)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "stderr never contained {needle:?}"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn run_s3_scenario(port: u16) -> S2Run {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return S2Run {
            replies: Vec::new(),
            stderr: String::new(),
        };
    }
    let decl_v0 = "fn bump_events(w: W) -> integer";
    let prog = test_tmp().join(format!("eh_s3_{port}_{}.loft", std::process::id()));
    fa::write(&prog, s3_fixture(port, decl_v0, "w.events = w.events + 1;")).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let err_path = test_tmp().join(format!("eh_s3_{port}_{}.err", std::process::id()));
    let err_file = fa::create(&err_path).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1"); // hermetic fixtures
    cmd.env("LOFT_LIVE_RELOAD", "1");
    cmd.arg("--interpret");
    cmd.process_group(0); // own group, so Guard can kill driver + grandchild
    let child = cmd
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));

    let ws = ws_connect(port);
    let mut last = 0i64;
    assert_eq!(s3_ping(&ws, &mut last), 1, "original body steps by 1");
    // Good edit: the step becomes +100; the world counter continues.
    fa::write(
        &prog,
        s3_fixture(port, decl_v0, "w.events = w.events + 100;"),
    )
    .unwrap();
    s3_await_step(&ws, &mut last, 100);
    // Broken edit: a real parse ERROR (the lenient parser downgrades a
    // missing operand to warning + null, so use an unknown name).  Sync on
    // the refusal line, then prove the +100 body still serves.
    fa::write(
        &prog,
        s3_fixture(port, decl_v0, "w.events = w.events + nosuchvar;"),
    )
    .unwrap();
    s3_await_stderr(&ws, &mut last, &err_path, "kept its old body");
    assert_eq!(
        s3_ping(&ws, &mut last),
        100,
        "broken edit must not change the body"
    );
    // Signature change: rejected; the +100 body still serves.
    fa::write(
        &prog,
        s3_fixture(
            port,
            "fn bump_events(w: W, extra: integer) -> integer",
            "w.events = w.events + extra;",
        ),
    )
    .unwrap();
    s3_await_stderr(&ws, &mut last, &err_path, "changed its signature");
    assert_eq!(
        s3_ping(&ws, &mut last),
        100,
        "sig change must not change the body"
    );
    drop(_guard); // kill now so the stderr file is complete
    let stderr = fa::read_to_string(&err_path).unwrap_or_default();
    let _ = fa::remove_file(&prog);
    let _ = fa::remove_file(&err_path);
    S2Run {
        replies: vec![last.to_string()],
        stderr,
    }
}

/// One full connect+upgrade ATTEMPT; `None` on any failure.  During the
/// swap's dual-bind overlap a dial can land on the DYING process's listener
/// queue and drop mid-upgrade — seats (and this harness) retry the whole
/// attempt, which converges on the new build within the gap bound.
fn ws_try_connect(port: u16) -> Option<TcpStream> {
    let stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let req = "GET /ws?t=0123456789abcdef0123456789abcdef HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
               Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
               Sec-WebSocket-Version: 13\r\n\r\n";
    (&stream).write_all(req.as_bytes()).ok()?;
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        (&stream).read_exact(&mut b).ok()?;
        head.push(b[0]);
    }
    String::from_utf8_lossy(&head)
        .contains("101")
        .then_some(stream)
}

/// Tolerant frame read for swap-gap detection: `None` = the connection
/// closed (the handover) or timed out.
fn ws_try_recv(stream: &TcpStream) -> Option<String> {
    let mut s = stream;
    let mut hdr = [0u8; 2];
    s.read_exact(&mut hdr).ok()?;
    let len = match hdr[1] & 0x7F {
        126 => {
            let mut b = [0u8; 2];
            s.read_exact(&mut b).ok()?;
            u16::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    if hdr[0] & 0x0F == 0x08 {
        return None; // close frame
    }
    let mut payload = vec![0u8; len];
    s.read_exact(&mut payload).ok()?;
    String::from_utf8(payload).ok()
}

/// @PLN18 08 scenario S5 — the native swap: a new process under a running
/// world.  One test drives the WHOLE heart pipeline: a compiled kernel
/// serves with a fn flipped to the interpreter (S2) → rollback legs (a
/// missing artifact is refused; a build that dies before serving rolls
/// back while the world keeps counting) → a live source edit (S3's
/// subject) → background rebuild (S4) → swap: the world counter crosses
/// the cutover EXACTLY continuous, the tick stamp never resets, the WS
/// seat's gap is bounded (measured — probe gate 5's seat-reconnect
/// verdict), and the flipped fn runs COMPILED in the new build (dispatch
/// reset: zero post-swap interp dispatches).
/// Kill any process running an `eh_s5` cache binary — OUR OWN fixture's
/// stem, exactly anchored.  The swap child outlives its parent chain by
/// DESIGN (it is the new server), so the process-group Guard alone cannot
/// be relied on across runs; with SO_REUSEPORT a stale orphan silently
/// SHARES the test port and poisons every dial (probe-caught).
fn s5_kill_stale(stem: &str) {
    if let Ok(out) = loft::platform::process::harness_command("pgrep")
        .arg("-f")
        .arg(stem)
        .output()
    {
        for pid in String::from_utf8_lossy(&out.stdout).split_whitespace() {
            if let Ok(pid) = pid.parse::<i32>() {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

/// Reap ANY process still bound to `port` before this test reuses it.  `s5_kill_stale`
/// greps for the cache-path stem, but a leaked native **swap child** (the hot-swapped v2
/// build) runs from a `loft_native_bin_*` path in the scratch dir — its command line does
/// NOT contain the stem, so the stem `pgrep` misses it.  If a prior run's `Guard::drop`
/// (the process-group kill) was skipped — e.g. nextest SIGKILLs a timed-out test, bypassing
/// unwinding — that orphan survives on the port, and the next `ws_connect(port)` binds to
/// it (a stale, already-flipped, high-count world → the s5/s7 full-suite flake).  A
/// port-scoped reap closes that gap regardless of the orphan's command line.  Call AFTER
/// `s5_kill_stale` and BEFORE spawning this run's child, so it never kills our own child.
fn reap_port(port: u16) {
    // Killing is not enough: `SIGKILL` is asynchronous, and with `SO_REUSEPORT` a dying
    // orphan's listener can still accept a connection while the kernel tears it down — so
    // a kill-then-immediately-bind still races onto the stale world.  The orphans are
    // reparented to init (not our children), so we cannot `waitpid` them; instead POLL
    // `lsof` until the port is genuinely free.  The happy path (no orphan) is a single
    // `lsof` that returns empty and exits at once; the loop is bounded so a genuinely
    // stuck holder surfaces via the spawn/connect below rather than hanging here.
    for _ in 0..40 {
        // LISTENERS only: a client holding a connection to the port — the test itself, once
        // it has dialled the kernel — is not an orphan, and killing it ended the test.
        let pids: Vec<i32> = match loft::platform::process::harness_command("lsof")
            .arg("-ti")
            .arg(format!("tcp:{port}"))
            .arg("-sTCP:LISTEN")
            .output()
        {
            Ok(out) => String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .filter_map(|p| p.parse::<i32>().ok())
                .collect(),
            Err(_) => return, // no lsof available — nothing to poll
        };
        if pids.is_empty() {
            return; // port is genuinely free
        }
        for pid in pids {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Kill this test's own cache-binary orphans when it ends, however it ends.
///
/// The stem is OWNED because the one that matters carries the RESOLVED port
/// (`common::bind_port`), which is not known until the test runs — a `&'static str` can only
/// spell the BASE port, and the two differ by this checkout's `LOFT_TEST_PORT_OFFSET` band,
/// which is never zero (`common::test_port`, `(cksum(path) % 6 + 1) * 2000`).  A stem built
/// from the base port therefore matches nothing on any checkout, and the guard runs its
/// `pgrep` against a port the process never had.
///
/// The PORT is reaped too: a compiled kernel runs as `.loft/cache/native-<hash>`, which holds no
/// stem, so a swap child the stem misses outlived the test on the port and the next run on the
/// machine shared it (`SO_REUSEPORT`).  `None` where the test has no port of its own.
struct S5Hygiene(String, Option<u16>);
impl Drop for S5Hygiene {
    fn drop(&mut self) {
        s5_kill_stale(&self.0);
        if let Some(port) = self.1 {
            reap_port(port);
        }
    }
}

// `s5_native_swap_under_running_world` went with the rustc writer (@PLN225 R4): its swap is
// `s5_c_swap_under_running_world` below, and its dispatch assertions were the writer's live tier.

/// @PLN18 08-S5 on the C backend — the same swap under a running world, every build a C one: the
/// serving build rebuilds its edited source in the background through the driver
/// (`--check --native-c`), boots the new C build detached with the world's store image, and
/// retires once it serves; the new build restores the world through the store converter (`bonus`
/// is an added field with a computed default).  The live tier's function flips have no C form, so
/// the dispatch assertions of the Rust-writer twin are not here.
#[test]
fn s5_c_swap_under_running_world() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    // Both stems carry a PORT, and the two ports are not the same one: a prior run's orphan
    // sits on this checkout's CANONICAL port (`test_port`, pure), while our own child lands on
    // whatever `bind_port` could actually take — which differs exactly when an orphan already
    // holds the canonical one, the case the sweep exists for.
    s5_kill_stale(&format!(
        "/.loft/cache/eh_s5cb_{}-",
        common::test_port(18150)
    )); // a stale orphan from a prior run shares the port
    std::thread::sleep(Duration::from_millis(200));
    let port = common::bind_port(18150);
    reap_port(port); // reap a leaked swap-child orphan the stem pgrep misses (flake guard)
    let _hygiene = S5Hygiene(format!("/.loft/cache/eh_s5cb_{port}-"), Some(port)); // OUR swap child dies at exit
    // A test-OWNED always-fails binary: /bin/false varies across platforms
    // and runners (macOS CI refused it — forensics pending); a temp script
    // is deterministic everywhere this unix-only suite runs.
    let bad_bin = test_tmp().join(format!("eh_s5cb_false_{port}.sh"));
    fa::write(&bad_bin, "#!/bin/sh\nexit 1\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fa::set_permissions(&bad_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bad_bin = bad_bin.to_string_lossy().into_owned();
    // v2 also GROWS the world (@PLN196 step 8): `bonus` is added with a default computed
    // from the record, so the swap must carry the world through the converter — the old
    // JSON snapshot left a field it did not have at null.
    let fixture = |ver: &str| {
        let (bonus_field, bonus_reply) = if ver == "v2" {
            (
                ", bonus: integer = $.events * 10",
                "if ev.payload == \"bonus\" { engine_host::send(ev.cid, \"bonus:{w.bonus}\"); return; }",
            )
        } else {
            ("", "")
        };
        format!(
            r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null{bonus_field} }}
fn bump_events(w: W) -> integer {{
  w.events = w.events + 1;
  w.events
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  resumed = engine_host::swap_world(w);
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = bump_events(w);
      if ev.payload == "rebuild" {{
        engine_host::send(ev.cid, "rebuild:{{engine_host::rebuild_start()}}");
        return;
      }}
      if ev.payload == "status" {{
        engine_host::send(ev.cid, "status:{{engine_host::rebuild_status()}}");
        return;
      }}
      if ev.payload == "swap" {{
        engine_host::send(ev.cid, "swap:{{engine_host::swap_start(engine_host::rebuild_artifact())}}");
        return;
      }}
      if ev.payload == "badpath" {{
        engine_host::send(ev.cid, "badpath:{{engine_host::swap_start("/nonexistent/binary")}}");
        return;
      }}
      if ev.payload == "badswap" {{
        engine_host::send(ev.cid, "badswap:{{engine_host::swap_start("{bad_bin}")}}");
        return;
      }}
      {bonus_reply}
      engine_host::send(ev.cid, "{ver}:{{ev.payload}}#{{n}}t{{w.ticks}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
        )
    };
    let prog = test_tmp().join(format!("eh_s5cb_{port}.loft"));
    fa::write(&prog, fixture("v1")).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let err_path = test_tmp().join(format!("eh_s5cb_{port}.err"));
    let err_file = fa::create(&err_path).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1"); // hermetic fixtures
    cmd.process_group(0);
    let child = cmd
        .arg("--no-warnings")
        .arg("--native-c")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));

    let stderr_now = || fa::read_to_string(&err_path).unwrap_or_default();
    let mut count = 0i64; // every event bumps the world counter
    let ws = ws_connect(port);
    let ask = |ws: &TcpStream, msg: &str, count: &mut i64| -> String {
        ws_send(ws, msg);
        *count += 1;
        ws_recv(ws)
    };
    // The flipped baseline serves (S2 still alive under this fixture).
    let r = ask(&ws, "a", &mut count);
    assert_eq!(
        r,
        format!("v1:a#{count}t")
            .rsplit_once('t')
            .unwrap()
            .0
            .to_string()
            + "t"
            + r.rsplit_once('t').unwrap().1,
        "shape — first-ask flake probe: raw={r:?} count={count}; subprocess stderr:\n{}",
        stderr_now()
    );
    assert!(r.starts_with(&format!("v1:a#{count}t")), "baseline: {r}");

    // Rollback leg 1: a missing artifact is refused outright (no freeze).
    assert_eq!(ask(&ws, "badpath", &mut count), "badpath:false");
    // Rollback leg 2: a build that dies before serving.  The freeze defers
    // the next replies; they drain after the rollback (recv timeout rides
    // it).  The world must keep counting and the old build keep serving.
    let badswap = ask(&ws, "badswap", &mut count);
    assert_eq!(
        badswap,
        "badswap:true",
        "swap_start must accept the test's false-binary; server stderr:\n{}",
        fa::read_to_string(&err_path).unwrap_or_default()
    );
    let r = ask(&ws, "b", &mut count);
    assert!(
        r.starts_with(&format!("v1:b#{count}t")),
        "post-rollback: {r}"
    );
    assert!(
        stderr_now().contains("rolled back"),
        "the dead build must roll back:\n{}",
        stderr_now()
    );

    // S3+S4: live edit, then background rebuild to ready.
    fa::write(&prog, fixture("v2")).unwrap();
    assert_eq!(ask(&ws, "rebuild", &mut count), "rebuild:true");
    let deadline = vm_deadline(300);
    loop {
        let st = ask(&ws, "status", &mut count);
        if st == "status:2" {
            break;
        }
        assert!(Instant::now() < deadline, "rebuild never ready");
        std::thread::sleep(Duration::from_millis(300));
    }

    // THE SWAP.  The ack arrives before the freeze; the world counter and
    // tick stamp in the LAST pre-swap reply are the continuity anchors.
    let r = ask(&ws, "c", &mut count);
    assert!(r.starts_with(&format!("v1:c#{count}t")), "pre-swap: {r}");
    let t_pre: i64 = r.rsplit_once('t').unwrap().1.parse().unwrap();
    assert_eq!(ask(&ws, "swap", &mut count), "swap:true");
    // The world is frozen after the swap event: its counter is `count` from here.
    let frozen = count;

    // Wait for the handover: the old process closes this connection.
    ws.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let gap_start = Instant::now();
    while ws_try_recv(&ws).is_some() {}
    // Reconnect into the NEW build (seat-reconnect semantics; measure it).
    // Full-attempt retry: a dial in the dual-bind overlap can land on the
    // dying process and drop mid-upgrade.
    let reconnect_deadline = vm_deadline(10);
    let new_ws = loop {
        if let Some(ws) = ws_try_connect(port) {
            break ws;
        }
        if Instant::now() >= reconnect_deadline {
            // Diagnostics: who exists, who listens, what the server said.
            let ps = loft::platform::process::harness_command("pgrep")
                .args(["-af", "eh_s5cb_18150"])
                .output();
            let ss = loft::platform::process::harness_command("ss")
                .args(["-tlnp"])
                .output();
            panic!(
                "never reconnected into the new build\n--- pgrep:\n{}\n--- ss -tlnp:\n{}\n--- server stderr tail:\n{}",
                String::from_utf8_lossy(&ps.map(|o| o.stdout).unwrap_or_default()),
                String::from_utf8_lossy(&ss.map(|o| o.stdout).unwrap_or_default())
                    .lines()
                    .filter(|l| l.contains("18150"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                stderr_now()
                    .lines()
                    .rev()
                    .take(8)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let gap = gap_start.elapsed();
    eprintln!("S5 swap gap (close -> serving reconnect): {gap:?}");
    assert!(
        gap < Duration::from_secs(3),
        "the swap gap must stay under the keepalive timeout: {gap:?}"
    );

    // Continuity: the new build serves v2 meaning over the SAME world —
    // counter exactly +1 (nothing lost, nothing duplicated), ticks never
    // reset.
    let marker = stderr_now();
    let r = ask(&new_ws, "d", &mut count);
    assert!(
        r.starts_with(&format!("v2:d#{count}t")),
        "the new build must serve the new meaning over the OLD world: {r}"
    );
    let t_post: i64 = r.rsplit_once('t').unwrap().1.parse().unwrap();
    // The added field took its default from the converted record: the counter at the freeze.
    assert_eq!(
        ask(&new_ws, "bonus", &mut count),
        format!("bonus:{}", frozen * 10),
        "the grown world's added field holds its computed default:\n{}",
        stderr_now()
    );
    assert!(
        t_post >= t_pre,
        "tick stamp must cross the swap monotonically ({t_pre} -> {t_post})"
    );
    assert!(
        marker.contains("loft-swap: world restored from"),
        "the new build must restore the snapshot:\n{marker}"
    );
    assert!(
        stderr_now().contains("loft-swap: handing over"),
        "the old build must hand over:\n{}",
        stderr_now()
    );
    drop(_guard);
    let _ = fa::remove_file(&prog);
    let _ = fa::remove_file(&err_path);
}

// Guards the finding written up in doc/security/2026-11-debug-channel-run-token.md.
/// @PLN18 08-S5 (connector half) — swap a CLIENT process under its running
/// world.  Driven over the client's own control endpoint: rebuild (a cache
/// hit — the self-swap) then swap; the retiring client signals the new
/// build via the READY file's CLIENT form ("connected" — a client's
/// serving is its connection), `run_client`'s swap step freezes meaning
/// while mechanics pump, and `swap_retired()` lets a reconnect wrapper
/// tell retirement from a dropped server (the projector's spin,
/// probe-caught live).  World continuity: the tick counter is a SCALAR, so
/// the snapshot restores it fully — the new process resumes counting from
/// the old one's value.
#[test]
fn s5_client_swap_under_running_world() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let port = common::bind_port(18116);
    const STEM: &str = "/.loft/cache/eh_s5c_";
    s5_kill_stale(STEM);
    let _hygiene = S5Hygiene(STEM.to_string(), Some(port));
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    let srv_prog = test_tmp().join(format!("eh_s5c_srv_{port}.loft"));
    fa::write(
        &srv_prog,
        format!(
            r#"
use engine_host;
struct W {{ t: integer not null }}
fn main() {{
  w = W {{ t: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{ }},
    fn() {{ w.t = w.t + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let mut scmd = loft::platform::process::harness_command(loft_bin());
    scmd.process_group(0);
    let server = scmd
        .arg("--interpret")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&srv_prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn server");
    let _sguard = Guard(Some(server));

    let cli_prog = test_tmp().join(format!("eh_s5c_cli_{port}.loft"));
    fa::write(
        &cli_prog,
        format!(
            r#"
use engine_host;
struct C {{ ticks: integer not null }}
fn main() {{
  c = C {{ ticks: 0 }};
  resumed = engine_host::swap_world(c);
  if resumed {{ println("client: resumed ticks={{c.ticks}}"); }}
  engine_host::run_client(engine_host::default_host(), {port}, 5000,
    fn(ev: engine_host::Event) {{ }},
    fn() {{
      c.ticks = c.ticks + 1;
      if c.ticks > 12000 {{ engine_host::client_stop(); }}
    }});
  if engine_host::swap_retired() {{ println("client: retired"); }}
}}
"#
        ),
    )
    .unwrap();
    let out_path = test_tmp().join(format!("eh_s5c_cli_{port}.out"));
    let err_path = test_tmp().join(format!("eh_s5c_cli_{port}.err"));
    let mut ccmd = loft::platform::process::harness_command(loft_bin());
    ccmd.env("LOFT_LIVE_FLIP", "1")
        .env("LOFT_DEBUG_CONTROL", "1")
        .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
    ccmd.process_group(0);
    let client = ccmd
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&cli_prog)
        .current_dir(&root)
        .stdout(Stdio::from(fa::create(&out_path).unwrap()))
        .stderr(Stdio::from(fa::create(&err_path).unwrap()))
        .spawn()
        .expect("spawn client");
    let mut cguard = Guard(Some(client));

    // Scrape the FIRST control endpoint.
    let deadline = vm_deadline(120);
    let ctl_port: u16 = loop {
        let out = fa::read_to_string(&out_path).unwrap_or_default();
        if let Some(rest) = out.split("debug control on 127.0.0.1:").nth(1) {
            break rest
                .split_whitespace()
                .next()
                .and_then(|p| p.trim().parse().ok())
                .expect("port parse");
        }
        assert!(Instant::now() < deadline, "client never announced: {out}");
        std::thread::sleep(Duration::from_millis(200));
    };

    // The control endpoint is not for a page of another site, which connects from loopback
    // like the agent below: its upgrade is refused (the interpreter's kernel here, the C
    // build's in `s5_c_client_swap_under_running_world`).
    assert!(
        ws_refused_as(ctl_port, "https://attacker.example"),
        "the control endpoint took another site's page"
    );
    // `@C172` — nor for a peer that does not name this run's token: another account on this
    // machine connects from loopback too.
    assert!(
        ws_refused_target(ctl_port, "/ws") && ws_refused_target(ctl_port, OTHER_TOKEN),
        "the control endpoint took a peer without the run's token"
    );
    // Drive the self-swap over the channel.
    let ctl = ws_connect(ctl_port);
    std::thread::sleep(Duration::from_millis(300)); // let some ticks land
    ws_send(&ctl, "D!:rebuild");
    assert_eq!(ws_recv(&ctl), "D:rebuild started");
    let deadline = vm_deadline(300);
    loop {
        std::thread::sleep(Duration::from_millis(200));
        ws_send(&ctl, "D!:rebuild?");
        let st = ws_recv(&ctl);
        if st == "D:rebuild 2" {
            break;
        }
        assert!(st == "D:rebuild 1", "rebuild status: {st}");
        assert!(Instant::now() < deadline, "rebuild never ready");
    }
    ws_send(&ctl, "D!:swap auto");
    assert_eq!(ws_recv(&ctl), "D:swap true");

    // The OLD driver chain exits (run_client returns 2 -> main ends).
    let deadline = vm_deadline(30);
    loop {
        if let Some(child) = cguard.0.as_mut()
            && child.try_wait().ok().flatten().is_some()
        {
            break;
        }
        assert!(Instant::now() < deadline, "old client never retired");
        std::thread::sleep(Duration::from_millis(100));
    }

    // Evidence: retirement printed; the NEW process resumed the world (a
    // scalar tick counter restores fully -> it resumed counting from a
    // positive value) and announced its own endpoint.
    let deadline = vm_deadline(30);
    let (resumed_ticks, ctl2_port): (i64, u16) = loop {
        let out = fa::read_to_string(&out_path).unwrap_or_default();
        let announce2 = out.match_indices("debug control on 127.0.0.1:").nth(1);
        if let (Some(rest), Some((idx, _))) =
            (out.split("client: resumed ticks=").nth(1), announce2)
        {
            let ticks = rest
                .split_whitespace()
                .next()
                .and_then(|t| t.parse().ok())
                .expect("ticks parse");
            let port = out[idx + "debug control on 127.0.0.1:".len()..]
                .split_whitespace()
                .next()
                .and_then(|p| p.parse().ok())
                .expect("ctl2 parse");
            break (ticks, port);
        }
        assert!(
            Instant::now() < deadline,
            "the new build never resumed/announced: {out}"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(
        resumed_ticks > 0,
        "the world must cross the swap (resumed ticks={resumed_ticks})"
    );
    let out = fa::read_to_string(&out_path).unwrap_or_default();
    assert!(
        out.contains("client: retired"),
        "swap_retired must fire: {out}"
    );

    // The new build is debuggable: quit it over ITS endpoint.
    let ctl2 = ws_connect(ctl2_port);
    ws_send(&ctl2, "D!:quit");
    assert_eq!(ws_recv(&ctl2), "D:quitting");
    let _ = fa::remove_file(&srv_prog);
    let _ = fa::remove_file(&cli_prog);
    let _ = fa::remove_file(&out_path);
    let _ = fa::remove_file(&err_path);
}

// Guards the finding written up in doc/security/2026-11-debug-channel-run-token.md.
/// @PLN18 08-S5, connector half, on the C backend: the client is a C build, rebuilt through the
/// driver (`--check --native-c`) and swapped over its own debug endpoint, as its Rust-writer twin
/// above is.
#[test]
fn s5_c_client_swap_under_running_world() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let port = common::bind_port(18151);
    const STEM: &str = "/.loft/cache/eh_s5cc_";
    s5_kill_stale(STEM);
    let _hygiene = S5Hygiene(STEM.to_string(), Some(port));
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    let srv_prog = test_tmp().join(format!("eh_s5cc_srv_{port}.loft"));
    fa::write(
        &srv_prog,
        format!(
            r#"
use engine_host;
struct W {{ t: integer not null }}
fn main() {{
  w = W {{ t: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{ }},
    fn() {{ w.t = w.t + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let mut scmd = loft::platform::process::harness_command(loft_bin());
    scmd.process_group(0);
    let server = scmd
        .arg("--interpret")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&srv_prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn server");
    let _sguard = Guard(Some(server));

    let cli_prog = test_tmp().join(format!("eh_s5cc_cli_{port}.loft"));
    fa::write(
        &cli_prog,
        format!(
            r#"
use engine_host;
struct C {{ ticks: integer not null }}
fn main() {{
  c = C {{ ticks: 0 }};
  resumed = engine_host::swap_world(c);
  if resumed {{ println("client: resumed ticks={{c.ticks}}"); }}
  engine_host::run_client(engine_host::default_host(), {port}, 5000,
    fn(ev: engine_host::Event) {{ }},
    fn() {{
      c.ticks = c.ticks + 1;
      if c.ticks > 12000 {{ engine_host::client_stop(); }}
    }});
  if engine_host::swap_retired() {{ println("client: retired"); }}
}}
"#
        ),
    )
    .unwrap();
    let out_path = test_tmp().join(format!("eh_s5cc_cli_{port}.out"));
    let err_path = test_tmp().join(format!("eh_s5cc_cli_{port}.err"));
    let mut ccmd = loft::platform::process::harness_command(loft_bin());
    ccmd.env("LOFT_DEBUG_CONTROL", "1")
        .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
    ccmd.process_group(0);
    let client = ccmd
        .arg("--no-warnings")
        .arg("--native-c")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&cli_prog)
        .current_dir(&root)
        .stdout(Stdio::from(fa::create(&out_path).unwrap()))
        .stderr(Stdio::from(fa::create(&err_path).unwrap()))
        .spawn()
        .expect("spawn client");
    let mut cguard = Guard(Some(client));

    // Scrape the FIRST control endpoint.
    let deadline = vm_deadline(120);
    let ctl_port: u16 = loop {
        let out = fa::read_to_string(&out_path).unwrap_or_default();
        if let Some(rest) = out.split("debug control on 127.0.0.1:").nth(1) {
            break rest
                .split_whitespace()
                .next()
                .and_then(|p| p.trim().parse().ok())
                .expect("port parse");
        }
        assert!(Instant::now() < deadline, "client never announced: {out}");
        std::thread::sleep(Duration::from_millis(200));
    };

    // Drive the self-swap over the channel.
    // The same refusal by the C build's kernel, which this client is.
    assert!(
        ws_refused_as(ctl_port, "https://attacker.example"),
        "the C build's control endpoint took another site's page"
    );
    assert!(
        ws_refused_target(ctl_port, "/ws") && ws_refused_target(ctl_port, OTHER_TOKEN),
        "the C build's control endpoint took a peer without the run's token"
    );
    let ctl = ws_connect(ctl_port);
    std::thread::sleep(Duration::from_millis(300)); // let some ticks land
    ws_send(&ctl, "D!:rebuild");
    assert_eq!(ws_recv(&ctl), "D:rebuild started");
    let deadline = vm_deadline(300);
    loop {
        std::thread::sleep(Duration::from_millis(200));
        ws_send(&ctl, "D!:rebuild?");
        let st = ws_recv(&ctl);
        if st == "D:rebuild 2" {
            break;
        }
        assert!(st == "D:rebuild 1", "rebuild status: {st}");
        assert!(Instant::now() < deadline, "rebuild never ready");
    }
    ws_send(&ctl, "D!:swap auto");
    assert_eq!(ws_recv(&ctl), "D:swap true");

    // The OLD driver chain exits (run_client returns 2 -> main ends).
    let deadline = vm_deadline(30);
    loop {
        if let Some(child) = cguard.0.as_mut()
            && child.try_wait().ok().flatten().is_some()
        {
            break;
        }
        assert!(Instant::now() < deadline, "old client never retired");
        std::thread::sleep(Duration::from_millis(100));
    }

    // Evidence: retirement printed; the NEW process resumed the world (a
    // scalar tick counter restores fully -> it resumed counting from a
    // positive value) and announced its own endpoint.
    let deadline = vm_deadline(30);
    let (resumed_ticks, ctl2_port): (i64, u16) = loop {
        let out = fa::read_to_string(&out_path).unwrap_or_default();
        let announce2 = out.match_indices("debug control on 127.0.0.1:").nth(1);
        if let (Some(rest), Some((idx, _))) =
            (out.split("client: resumed ticks=").nth(1), announce2)
        {
            let ticks = rest
                .split_whitespace()
                .next()
                .and_then(|t| t.parse().ok())
                .expect("ticks parse");
            let port = out[idx + "debug control on 127.0.0.1:".len()..]
                .split_whitespace()
                .next()
                .and_then(|p| p.parse().ok())
                .expect("ctl2 parse");
            break (ticks, port);
        }
        assert!(
            Instant::now() < deadline,
            "the new build never resumed/announced: {out}"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(
        resumed_ticks > 0,
        "the world must cross the swap (resumed ticks={resumed_ticks})"
    );
    let out = fa::read_to_string(&out_path).unwrap_or_default();
    assert!(
        out.contains("client: retired"),
        "swap_retired must fire: {out}"
    );

    // The new build is debuggable: quit it over ITS endpoint.
    let ctl2 = ws_connect(ctl2_port);
    ws_send(&ctl2, "D!:quit");
    assert_eq!(ws_recv(&ctl2), "D:quitting");
    let _ = fa::remove_file(&srv_prog);
    let _ = fa::remove_file(&cli_prog);
    let _ = fa::remove_file(&out_path);
    let _ = fa::remove_file(&err_path);
}

// Guards the finding written up in doc/security/2026-11-debug-control-origin.md.
/// @PLN18 08-S7 (connector half) — debug a CLIENT process via its own
/// control endpoint.  A connector has no game port a debugger could dial,
/// so under LOFT_DEBUG_CONTROL=1 it binds a loopback listener and announces
/// "engine_host: debug control on 127.0.0.1:<port>" on stdout (the editor
/// scrapes that line exactly like a server's port announce).  The SAME D!:
/// protocol drives it: bp (entry, name-keyed) -> hit with
/// frame bindings while the client's tick is HELD (its mini-pump keeps the
/// server connection alive) -> eval -> resume -> a SECOND hit (still armed,
/// still serving) -> quit over the channel.
#[test]
fn s7_client_debug_over_its_own_endpoint() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let port = common::bind_port(18115);
    const STEM: &str = "/.loft/cache/eh_s7c_";
    s5_kill_stale(STEM);
    let _hygiene = S5Hygiene(STEM.to_string(), Some(port));
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // A minimal kernel server for the client to ride against.
    let srv_prog = test_tmp().join(format!("eh_s7c_srv_{port}.loft"));
    fa::write(
        &srv_prog,
        format!(
            r#"
use engine_host;
struct W {{ t: integer not null }}
fn main() {{
  w = W {{ t: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{ }},
    fn() {{ w.t = w.t + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let mut scmd = loft::platform::process::harness_command(loft_bin());
    scmd.process_group(0);
    let server = scmd
        .arg("--interpret")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&srv_prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn server");
    let _sguard = Guard(Some(server));

    // The debuggable client, on the interpreter (`@C170`): tick_step is the breakpoint target.
    let cli_prog = test_tmp().join(format!("eh_s7c_cli_{port}.loft"));
    fa::write(
        &cli_prog,
        format!(
            r#"
use engine_host;
struct C {{ ticks: integer not null }}
fn tick_step(c: C) -> integer {{
  c.ticks = c.ticks + 1;
  c.ticks
}}
fn main() {{
  c = C {{ ticks: 0 }};
  engine_host::run_client(engine_host::default_host(), {port}, 50000,
    fn(ev: engine_host::Event) {{ }},
    fn() {{
      t = tick_step(c);
      if t > 2400 {{ engine_host::client_stop(); }}
    }});
  println("client: done");
}}
"#
        ),
    )
    .unwrap();
    let out_path = test_tmp().join(format!("eh_s7c_cli_{port}.out"));
    let err_path = test_tmp().join(format!("eh_s7c_cli_{port}.err"));
    let mut ccmd = loft::platform::process::harness_command(loft_bin());
    ccmd.env("LOFT_DEBUG_CONTROL", "1")
        .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
    ccmd.process_group(0);
    let client = ccmd
        .arg("--interpret")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&cli_prog)
        .current_dir(&root)
        .stdout(Stdio::from(fa::create(&out_path).unwrap()))
        .stderr(Stdio::from(fa::create(&err_path).unwrap()))
        .spawn()
        .expect("spawn client");
    let mut cguard = Guard(Some(client));

    // Scrape the announced control port (the editor's exact move).
    let deadline = vm_deadline(120);
    let ctl_port: u16 = loop {
        let out = fa::read_to_string(&out_path).unwrap_or_default();
        if let Some(rest) = out.split("debug control on 127.0.0.1:").nth(1) {
            break rest
                .split_whitespace()
                .next()
                .and_then(|p| p.trim().parse().ok())
                .expect("port parse");
        }
        assert!(
            Instant::now() < deadline,
            "client never announced its control endpoint: {out}"
        );
        std::thread::sleep(Duration::from_millis(200));
    };

    let ctl = ws_connect(ctl_port);
    ws_send(&ctl, "D!:bp tick_step");
    assert_eq!(ws_recv(&ctl), "D:ok bp tick_step");
    let hit = ws_recv(&ctl); // the next tick pauses
    assert!(
        hit.starts_with("D:hit tick_step") && hit.contains("c="),
        "hit with bindings: {hit}"
    );
    ws_send(&ctl, "D!:eval c");
    let ev = ws_recv(&ctl);
    assert!(
        ev.starts_with("D:eval c=") && ev.contains("ticks"),
        "frame eval: {ev}"
    );
    ws_send(&ctl, "D!:resume");
    assert_eq!(ws_recv(&ctl), "D:resumed");
    // Still armed, still serving: the NEXT tick hits again.
    let hit2 = ws_recv(&ctl);
    assert!(hit2.starts_with("D:hit tick_step"), "re-hit: {hit2}");
    ws_send(&ctl, "D!:quit");
    assert_eq!(ws_recv(&ctl), "D:quitting");
    // The client process exits on quit.
    let deadline = vm_deadline(10);
    loop {
        if let Some(child) = cguard.0.as_mut()
            && child.try_wait().ok().flatten().is_some()
        {
            break;
        }
        assert!(Instant::now() < deadline, "client never exited on D!:quit");
        std::thread::sleep(Duration::from_millis(100));
    }
    let stderr = fa::read_to_string(&err_path).unwrap_or_default();
    assert!(
        stderr.contains("loft-debug: paused in tick_step"),
        "the pause must be real:\n{stderr}"
    );
    let _ = fa::remove_file(&srv_prog);
    let _ = fa::remove_file(&cli_prog);
    let _ = fa::remove_file(&out_path);
    let _ = fa::remove_file(&err_path);
}

/// @PLN18 08 scenario S8 — THE STANDING DIFFERENTIAL: one meaning scenario
/// executed in four tier states — interpreted, compiled, interpreted-swap (an
/// interpreted process REPLACED mid-sequence by its compiled build through a
/// control-channel self-swap), and post-swap (a compiled process replaced the
/// same way) — with byte-equal game transcripts.  Goal D's sweep extended to
/// the mixed states; it pins "a target change is observable only as speed"
/// permanently.  Positive control per swap leg: it must really restore the
/// world across a new process.  The rustc writer's mixed state (a compiled fn
/// flipped into its live tier) went with the writer (@PLN225 R4); `@C170` puts
/// the development tier in the interpreter, and its swap into the C build is
/// the mixed state now.
// @speed 1.1
#[test]
fn s8_standing_four_state_differential() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    // Through `common::bind_port`, as every other kernel scenario here: the raw ports were
    // shared by every checkout on the machine, so a sibling's run met this one's kernel.
    let legs = [
        ("interpreted", common::bind_port(18110)),
        ("compiled", common::bind_port(18111)),
        ("interpreted-swap", common::bind_port(18112)),
        ("post-swap", common::bind_port(18113)),
    ];
    let mut transcripts = Vec::new();
    for (mode, port) in legs {
        transcripts.push((mode, run_s8_leg(mode, port)));
    }
    let want = vec!["got:a#1", "got:b#2", "got:c#3", "got:d#4"];
    for (mode, t) in &transcripts {
        assert_eq!(
            t, &want,
            "S8: the {mode} tier must produce the canonical transcript"
        );
    }
}

fn run_s8_leg(mode: &str, port: u16) -> Vec<String> {
    let stem = format!("/.loft/cache/eh_s8_{port}-");
    s5_kill_stale(&stem);
    // A compiled kernel runs as `.loft/cache/native-<hash>`, whose command line holds no stem,
    // and the post-swap leg's SWAPPED kernel is a new process the group kill below does not
    // reach.  Left on the port, every later run on the machine shares it (`SO_REUSEPORT`) and
    // reads a random one: "D:rebuild refused", a rebuild never ready, or an empty stderr.
    reap_port(port);
    let fixture = format!(
        r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
fn bump_events(w: W) -> integer {{
  w.events = w.events + 1;
  w.events
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  resumed = engine_host::swap_world(w);
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = bump_events(w);
      engine_host::send(ev.cid, "got:{{ev.payload}}#{{n}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
    );
    let prog = test_tmp().join(format!("eh_s8_{port}.loft"));
    fa::write(&prog, &fixture).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let err_path = test_tmp().join(format!("eh_s8_{port}.err"));
    let err_file = fa::create(&err_path).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1"); // hermetic fixtures
    match mode {
        "interpreted" => {
            cmd.arg("--interpret");
        }
        "compiled" => {}
        "interpreted-swap" => {
            cmd.arg("--interpret")
                .env("LOFT_DEBUG_CONTROL", "1")
                .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
        }
        "post-swap" => {
            cmd.env("LOFT_DEBUG_CONTROL", "1")
                .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
        }
        _ => unreachable!(),
    }
    let swaps = mode.ends_with("swap");
    cmd.process_group(0);
    let child = cmd
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));
    let _hygiene_kill = scopeguard_kill(stem.clone());

    let mut replies = Vec::new();
    let ws = ws_connect(port);
    ws_send(&ws, "a");
    replies.push(ws_recv(&ws));
    ws_send(&ws, "b");
    replies.push(ws_recv(&ws));

    let tail_ws = if swaps {
        // THE SELF-SWAP between b and c: rebuild the UNCHANGED source (for a
        // compiled process, a cache hit on the artifact it runs), swap to it —
        // a new process under the same world — then finish the sequence.
        let ctl = ws_connect(port);
        ws_send(&ctl, "D!:rebuild");
        assert_eq!(ws_recv(&ctl), "D:rebuild started");
        let deadline = vm_deadline(120);
        loop {
            ws_send(&ctl, "D!:rebuild?");
            let st = ws_recv(&ctl);
            if st == "D:rebuild 2" {
                break;
            }
            assert!(Instant::now() < deadline, "self-rebuild never ready");
            std::thread::sleep(Duration::from_millis(200));
        }
        ws_send(&ctl, "D!:swap auto");
        assert_eq!(ws_recv(&ctl), "D:swap true");
        ws.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        while ws_try_recv(&ws).is_some() {}
        let reconnect_deadline = vm_deadline(10);
        loop {
            if let Some(nws) = ws_try_connect(port) {
                break nws;
            }
            assert!(
                Instant::now() < reconnect_deadline,
                "never reconnected after the self-swap"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    } else {
        ws
    };
    ws_send(&tail_ws, "c");
    replies.push(ws_recv(&tail_ws));
    ws_send(&tail_ws, "d");
    replies.push(ws_recv(&tail_ws));
    drop(_guard);
    reap_port(port); // the swapped kernel outlives the group kill above

    // Per-leg positive controls: the tier state must be REAL, not silent.
    let stderr = fa::read_to_string(&err_path).unwrap_or_default();
    if swaps {
        assert!(
            stderr.contains("loft-swap: world restored"),
            "the {mode} leg must restore the world:\n{stderr}"
        );
        assert!(
            stderr.contains("handing over"),
            "the {mode} leg must hand over:\n{stderr}"
        );
    }
    let _ = fa::remove_file(&prog);
    let _ = fa::remove_file(&err_path);
    replies
}

/// Kill any leftover process running the leg's cache binary at scope end
/// (the swap child outlives the Guard's process group by design).
fn scopeguard_kill(stem: String) -> impl Drop {
    struct K(String);
    impl Drop for K {
        fn drop(&mut self) {
            s5_kill_stale(&self.0);
        }
    }
    K(stem)
}

/// @PLN18 08 scenario S7 — the debugger loop end-to-end (@PLN16 6b/6c
/// convergence): a scripted control-channel session against a serving
/// interpreted kernel (`@C170`: the debugger lives in the interpreter),
/// asserting each stage IN ORDER — breakpoint hit with
/// frame bindings (the pause's mini-pump keeps mechanics alive), frame
/// eval, live edit acknowledged through the pause (the S3 poll-now),
/// resume, the SECOND hit proving breakpoint re-resolution across the
/// reload (offsets moved, identity did not), rebuild driven over the
/// channel, swap — and the program interpreted again, serving the edit over the
/// RESTORED world and hitting a breakpoint set in it: the session keeps its
/// debugger across a rebuild (`@C170`).
// @speed 2.4
#[test]
fn s7_debugger_loop_end_to_end() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    // The canonical port for the prior run's orphan, the resolved one for our own child —
    // see `s5_c_swap_under_running_world` for why they are two different numbers.
    s5_kill_stale(&format!("/.loft/cache/eh_s7_{}-", common::test_port(18108)));
    std::thread::sleep(Duration::from_millis(200));
    let port = common::bind_port(18108);
    reap_port(port); // reap a leaked swap-child orphan the stem pgrep misses (flake guard)
    let _hygiene = S5Hygiene(format!("/.loft/cache/eh_s7_{port}-"), Some(port));
    // The edit touches ONLY the named fn (lambdas don't reload — the
    // documented v1 boundary); each build's identity shows in the STEP:
    // +1 = original, +100 = the edit (and post-swap, its compiled form).
    let fixture = |step: u32| {
        format!(
            r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
fn bump_events(w: W) -> integer {{
  w.events = w.events + {step};
  w.events
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  resumed = engine_host::swap_world(w);
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = bump_events(w);
      engine_host::send(ev.cid, "got:{{ev.payload}}#{{n}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
        )
    };
    let prog = test_tmp().join(format!("eh_s7_{port}.loft"));
    fa::write(&prog, fixture(1)).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let err_path = test_tmp().join(format!("eh_s7_{port}.err"));
    let err_file = fa::create(&err_path).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1"); // hermetic fixtures
    cmd.env("LOFT_LIVE_RELOAD", "1")
        .env("LOFT_DEBUG_CONTROL", "1")
        .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
    cmd.process_group(0);
    let child = cmd
        .arg("--interpret")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));

    let ctl = ws_connect(port);
    let game = ws_connect(port);

    // Stage 1: breakpoint set over the control channel (sets + flips).
    ws_send(&ctl, "D!:bp bump_events");
    assert_eq!(ws_recv(&ctl), "D:ok bp bump_events");

    // Stage 2: the hit, with frame bindings (the game's reply is HELD —
    // the dispatch is paused; mechanics stay alive underneath).
    ws_send(&game, "a");
    let hit = ws_recv(&ctl);
    assert!(
        hit.starts_with("D:hit bump_events") && hit.contains("w="),
        "first hit with bindings: {hit}"
    );

    // Stage 3: evaluate a frame variable at the pause.
    ws_send(&ctl, "D!:eval w");
    let ev = ws_recv(&ctl);
    assert!(
        ev.starts_with("D:eval w=") && ev.contains("events"),
        "frame eval: {ev}"
    );

    // Stage 4: live edit THROUGH the pause (the S3 poll-now finding),
    // structured ack.  The 200 ms reload throttle needs the edit to settle.
    fa::write(&prog, fixture(100)).unwrap();
    std::thread::sleep(Duration::from_millis(350));
    ws_send(&ctl, "D!:reload");
    assert_eq!(ws_recv(&ctl), "D:reload applied");

    // Stage 5: resume — the held call completes on the OLD body (append-only).
    ws_send(&ctl, "D!:resume");
    assert_eq!(ws_recv(&ctl), "D:resumed");
    assert_eq!(ws_recv(&game), "got:a#1");

    // Stage 6: the next call runs the NEW body AND hits again — breakpoint
    // re-resolution across the reload (offsets moved, identity did not).
    ws_send(&game, "b");
    let hit2 = ws_recv(&ctl);
    assert!(
        hit2.starts_with("D:hit bump_events"),
        "re-resolved hit: {hit2}"
    );
    ws_send(&ctl, "D!:resume");
    assert_eq!(ws_recv(&ctl), "D:resumed");
    assert_eq!(ws_recv(&game), "got:b#101");

    // Stage 7: rebuild over the channel; poll to ready.
    ws_send(&ctl, "D!:rebuild");
    assert_eq!(ws_recv(&ctl), "D:rebuild started");
    let deadline = vm_deadline(300);
    loop {
        std::thread::sleep(Duration::from_millis(300));
        ws_send(&ctl, "D!:rebuild?");
        let st = ws_recv(&ctl);
        if st == "D:rebuild 2" {
            break;
        }
        assert!(st == "D:rebuild 1", "rebuild status: {st}");
        assert!(Instant::now() < deadline, "rebuild never ready");
    }

    // Stage 8: swap over the channel; the seat reconnects into the new build.
    ws_send(&ctl, "D!:swap auto");
    assert_eq!(ws_recv(&ctl), "D:swap true");
    ctl.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    while ws_try_recv(&ctl).is_some() {}
    let reconnect_deadline = vm_deadline(10);
    let game2 = loop {
        if let Some(g) = ws_try_connect(port) {
            break g;
        }
        assert!(
            Instant::now() < reconnect_deadline,
            "never reconnected into the new build"
        );
        std::thread::sleep(Duration::from_millis(100));
    };

    // Stage 9: the new build serves the edit over the RESTORED world (events=101).
    ws_send(&game2, "c");
    assert_eq!(ws_recv(&game2), "got:c#201");

    // Stage 10: the successor is the program interpreted again, so the session keeps its
    // debugger across the swap: a breakpoint set over a new control connection is hit there.
    let ctl2 = ws_connect(port);
    ws_send(&ctl2, "D!:bp bump_events");
    assert_eq!(ws_recv(&ctl2), "D:ok bp bump_events");
    ws_send(&game2, "d");
    let hit3 = ws_recv(&ctl2);
    assert!(
        hit3.starts_with("D:hit bump_events"),
        "a hit in the swapped-in process: {hit3}"
    );
    ws_send(&ctl2, "D!:resume");
    assert_eq!(ws_recv(&ctl2), "D:resumed");
    assert_eq!(ws_recv(&game2), "got:d#301");

    let stderr = fa::read_to_string(&err_path).unwrap_or_default();
    assert!(
        stderr.contains("loft-debug: paused in bump_events"),
        "{stderr}"
    );
    assert!(stderr.contains("loft-swap: world restored"), "{stderr}");
    drop(_guard);
    let _ = fa::remove_file(&prog);
    let _ = fa::remove_file(&err_path);
}

/// @PLN18 08 scenario S4 — the background rebuild: the serve host compiles
/// the full project (a real rustc run) while the OLD build keeps serving.
/// Asserts the design's three clauses:
/// (a) the artifact lands and corresponds to the source — a repeat request
///     on unchanged source is an instant cache hit on the SAME path;
/// (b) build isolation — the tick counter keeps advancing in every poll
///     interval while rustc runs (probe gate 4);
/// (c) an edit DURING the build invalidates it — "requeued" on stderr, and
///     the final artifact is the settled source's build.
/// The during-build edit sets the source back to the spawn content; the
/// cache keeps ONE binary per source stem, so the unique-content build
/// evicts it and the requeued build is a second real rustc — both builds
/// are measurement windows for (b).
// @speed 2.3
#[test]
fn s4_background_rebuild_under_serving_kernel() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let port = common::bind_port(18099);
    // Tick step: unique per run -> the rebuild is ALWAYS a cache miss (a
    // real rustc window for (b)/(c)); behavior-equal (ticks just advance).
    let unique_step = (std::process::id() % 1000) + 2;
    let fixture = |tick_step: u32| {
        format!(
            r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      if ev.payload == "rebuild" {{
        engine_host::send(ev.cid, "rebuild:{{engine_host::rebuild_start()}}");
        return;
      }}
      if ev.payload == "status" {{
        engine_host::send(ev.cid, "status:{{engine_host::rebuild_status()}}");
        return;
      }}
      if ev.payload == "artifact" {{
        engine_host::send(ev.cid, "artifact:{{engine_host::rebuild_artifact()}}");
        return;
      }}
      engine_host::send(ev.cid, "ticks:{{w.ticks}}");
    }},
    fn() {{ w.ticks = w.ticks + {tick_step}; }});
}}
"#
        )
    };
    let prog = test_tmp().join(format!("eh_s4_{port}.loft"));
    fa::write(&prog, fixture(1)).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let err_path = test_tmp().join(format!("eh_s4_{port}.err"));
    let err_file = fa::create(&err_path).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1"); // hermetic fixtures
    cmd.process_group(0);
    let child = cmd
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));

    let ws = ws_connect(port);
    let ask = |msg: &str| -> String {
        ws_send(&ws, msg);
        ws_recv(&ws)
    };
    let ticks = |reply: String| -> i64 {
        reply
            .strip_prefix("ticks:")
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("unparseable {reply:?}"))
    };

    // ── Phase 1 (b): a clean unique-content rebuild — a real rustc window
    // with no interference; every poll interval must show tick progress.
    // (The running v0 binary is unaffected: reload is OFF.)
    fa::write(&prog, fixture(unique_step)).unwrap();
    assert_eq!(ask("rebuild"), "rebuild:true");
    let mut last_ticks = ticks(ask("t"));
    let deadline = vm_deadline(300);
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let now_ticks = ticks(ask("t"));
        assert!(
            now_ticks > last_ticks,
            "tick stalled during the background build (build isolation broken)"
        );
        last_ticks = now_ticks;
        let st = ask("status");
        if st == "status:2" {
            break;
        }
        assert!(
            st == "status:1",
            "rebuild must stay building/ready, got {st}"
        );
        assert!(Instant::now() < deadline, "rebuild never became ready");
    }

    // ── Phase 2 (c): an edit DURING a build invalidates it.  The snapshot
    // is taken at request time, so wherever the edit lands relative to the
    // child's own file read, completion sees drift -> requeue.  The settled
    // content (v0) is already cached -> the requeued build converges fast.
    fa::write(&prog, fixture(unique_step + 1)).unwrap();
    assert_eq!(ask("rebuild"), "rebuild:true");
    fa::write(&prog, fixture(1)).unwrap();
    let deadline = vm_deadline(300);
    loop {
        let st = ask("status");
        if st == "status:2" {
            break;
        }
        assert!(
            st == "status:1",
            "requeue path must stay building, got {st}"
        );
        assert!(Instant::now() < deadline, "requeued rebuild never ready");
        std::thread::sleep(Duration::from_millis(300));
    }
    let stderr = fa::read_to_string(&err_path).unwrap_or_default();
    assert!(
        stderr.contains("rebuild stale (source changed during build) — requeued"),
        "the mid-build edit must requeue:\n{stderr}"
    );
    // ── Phase 2 (c'): a build that FAILED on a source edited since must requeue too, not
    // report failure.  The source is a broken one when the build is requested; the build is
    // given time to read it and fail (the driver rejects it in ~40 ms) WITHOUT a poll, since
    // completion is judged at the poll; then the settled source is written and polled.  So the
    // build failed for certain and the drift is certain — the shape of a build that read a
    // file halfway through being rewritten.  Rewriting at once instead lets the child read the
    // settled source and succeed, which never reaches the failure arm.  Before drift was
    // checked ahead of the exit status this read `status:3` and left the source unbuilt.
    fa::write(&prog, "fn main( {").unwrap();
    assert_eq!(ask("rebuild"), "rebuild:true");
    std::thread::sleep(Duration::from_secs(2));
    fa::write(&prog, fixture(1)).unwrap();
    let deadline = vm_deadline(300);
    loop {
        let st = ask("status");
        if st == "status:2" {
            break;
        }
        assert!(
            st == "status:1",
            "a failed build of a source edited since must requeue, got {st}"
        );
        assert!(Instant::now() < deadline, "requeued rebuild never ready");
        std::thread::sleep(Duration::from_millis(300));
    }
    // (a) the artifact exists and is the settled source's build.
    let artifact = ask("artifact");
    let path = artifact.strip_prefix("artifact:").unwrap().to_string();
    assert!(!path.is_empty(), "ready artifact must have a path");
    assert!(
        fa::exists(std::path::Path::new(&path)),
        "artifact must exist: {path}"
    );
    // (a) repeat request on unchanged source: instant cache hit, SAME path.
    assert_eq!(ask("rebuild"), "rebuild:true");
    let deadline = vm_deadline(60);
    loop {
        let st = ask("status");
        if st == "status:2" {
            break;
        }
        assert!(Instant::now() < deadline, "cache-hit rebuild never ready");
        std::thread::sleep(Duration::from_millis(250));
    }
    assert_eq!(
        ask("artifact"),
        format!("artifact:{path}"),
        "unchanged source must yield the SAME artifact (hash-stable)"
    );
    drop(_guard);
    let _ = fa::remove_file(&prog);
    let _ = fa::remove_file(&err_path);
}

/// A development game switches to full speed and back without losing its world (`@C170`).
/// The game is served on the interpreter, where its debugger lives; `D!:swap fast` hands the
/// running world to its shipped build (`rebuild fast`, `--ship`), so its speed is the speed it
/// ships at — a semantics build is refused for it — and
/// `D!:swap dev` hands it back to the program interpreted again, debugger and all.  Each leg
/// is told by what only that tier answers: a flip of a function that exists is `true` on the
/// interpreter and `false` on the C, and a breakpoint is hit only on the interpreter.  The
/// world's counter carries across both swaps (1, then 2, then 3).
// @speed 2.4
#[test]
fn a_dev_game_switches_to_full_speed_and_back() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    s5_kill_stale(&format!("/.loft/cache/eh_s9_{}-", common::test_port(18117)));
    std::thread::sleep(Duration::from_millis(200));
    let port = common::bind_port(18117);
    reap_port(port);
    let _hygiene = S5Hygiene(format!("/.loft/cache/eh_s9_{port}-"), Some(port));
    let src = format!(
        r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
fn bump_events(w: W) -> integer {{
  w.events = w.events + 1;
  w.events
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  resumed = engine_host::swap_world(w);
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = bump_events(w);
      engine_host::send(ev.cid, "got:{{ev.payload}}#{{n}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
    );
    let prog = test_tmp().join(format!("eh_s9_{port}.loft"));
    fa::write(&prog, src).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let err_path = test_tmp().join(format!("eh_s9_{port}.err"));
    let err_file = fa::create(&err_path).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1")
        .env("LOFT_LIVE_RELOAD", "1")
        .env("LOFT_DEBUG_CONTROL", "1")
        .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
    cmd.process_group(0);
    let child = cmd
        .arg("--interpret")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));
    let reconnect = |what: &str| {
        let deadline = vm_deadline(20);
        loop {
            if let Some(g) = ws_try_connect(port) {
                break g;
            }
            assert!(Instant::now() < deadline, "never reconnected into {what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let swap = |ctl: &TcpStream, to: &str| {
        // Full speed is the shipped build: `rebuild fast` builds it (`--ship`).
        ws_send(
            ctl,
            if to == "fast" {
                "D!:rebuild fast"
            } else {
                "D!:rebuild"
            },
        );
        assert_eq!(ws_recv(ctl), "D:rebuild started");
        let deadline = vm_deadline(300);
        loop {
            std::thread::sleep(Duration::from_millis(300));
            ws_send(ctl, "D!:rebuild?");
            let st = ws_recv(ctl);
            if st == "D:rebuild 2" {
                break;
            }
            assert!(st == "D:rebuild 1", "rebuild status: {st}");
            assert!(Instant::now() < deadline, "rebuild never ready");
        }
        ws_send(ctl, &format!("D!:swap {to}"));
        assert_eq!(ws_recv(ctl), "D:swap true", "swap {to}");
        ctl.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        while ws_try_recv(ctl).is_some() {}
    };

    // Dev, on the interpreter: a flip of a function that exists answers true.
    let ctl = ws_connect(port);
    let game = ws_connect(port);
    ws_send(&game, "a");
    assert_eq!(ws_recv(&game), "got:a#1");
    ws_send(&ctl, "D!:flip bump_events");
    assert_eq!(ws_recv(&ctl), "D:flip true", "the dev game is interpreted");
    // No shipped build is ready, so full speed refuses: a speed measured on a semantics
    // build would not be the speed the game ships at.
    ws_send(&ctl, "D!:swap fast");
    assert_eq!(
        ws_recv(&ctl),
        "D:swap false",
        "full speed waits for `rebuild fast`"
    );

    // Fast: the world moves to the C build, which flips nothing.
    swap(&ctl, "fast");
    let game = reconnect("the fast build");
    let ctl = ws_connect(port);
    ws_send(&game, "b");
    assert_eq!(
        ws_recv(&game),
        "got:b#2",
        "the world carried into the fast build"
    );
    ws_send(&ctl, "D!:flip bump_events");
    assert_eq!(ws_recv(&ctl), "D:flip false", "the fast build is the C");

    // Dev again: the world comes back, and so does the debugger.
    swap(&ctl, "dev");
    let game = reconnect("the dev build");
    let ctl = ws_connect(port);
    ws_send(&ctl, "D!:bp bump_events");
    assert_eq!(ws_recv(&ctl), "D:ok bp bump_events");
    ws_send(&game, "c");
    let hit = ws_recv(&ctl);
    assert!(
        hit.starts_with("D:hit bump_events"),
        "a hit after the way back: {hit}"
    );
    ws_send(&ctl, "D!:resume");
    assert_eq!(ws_recv(&ctl), "D:resumed");
    assert_eq!(ws_recv(&game), "got:c#3", "the world carried back");
    drop(_guard);
    let _ = fa::remove_file(&prog);
    let _ = fa::remove_file(&err_path);
}

/// @PLN18 08 scenario S2 — `live_flip` asked LIVE under a serving kernel.
/// The flip target (`bump_events(w: W) -> integer`) mutates the shared world;
/// the event counter must count monotonically across every flip request
/// (state continuity is the whole claim).  The flip is driven by a CONTROL
/// INPUT (a WS message -> `live_flip`), and the meaning transcript of the
/// compiled run is byte-identical to the interpreted run of the same fixture
/// (the differential leg).  The compiled build has no live tier to flip into
/// (`@C170`), so the rustc writer's dispatch sentinel is not asked of it
/// (@PLN225 R4): the flip answers false there, as on the interpreter.
#[test]
fn s2_live_flip_under_serving_kernel() {
    let native = run_s2_scenario(18095, false);
    let interp = run_s2_scenario(18096, true);
    assert_eq!(
        native.replies, interp.replies,
        "S2 differential: a flip request must be meaning-invisible"
    );
}

struct S2Run {
    replies: Vec<String>,
    stderr: String,
}

fn run_s2_scenario(port: u16, interpret: bool) -> S2Run {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return S2Run {
            replies: Vec::new(),
            stderr: String::new(),
        };
    }
    let prog = test_tmp().join(format!("eh_s2_{port}_{}.loft", std::process::id()));
    fa::write(
        &prog,
        format!(
            r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
fn bump_events(w: W) -> integer {{
  w.events = w.events + 1;
  w.events
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = bump_events(w);
      if ev.payload == "flip" {{
        engine_host::live_flip("bump_events", true);
        engine_host::send(ev.cid, "flip-ack#{{n}}");
        return;
      }}
      if ev.payload == "unflip" {{
        engine_host::live_flip("bump_events", false);
        engine_host::send(ev.cid, "unflip-ack#{{n}}");
        return;
      }}
      engine_host::broadcast("got:{{ev.payload}}#{{n}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let err_path = test_tmp().join(format!("eh_s2_{port}_{}.err", std::process::id()));
    let err_file = fa::create(&err_path).unwrap();
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1"); // hermetic fixtures
    if interpret {
        cmd.arg("--interpret");
    }
    cmd.process_group(0); // own group, so Guard can kill driver + grandchild
    let child = cmd
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));

    let ws = ws_connect(port);
    let mut replies = Vec::new();
    // a -> flip -> b -> unflip -> c; the counter must cross every flip
    // request without a gap or repeat (1..=5).
    for msg in ["a", "flip", "b", "unflip", "c"] {
        ws_send(&ws, msg);
        replies.push(ws_recv(&ws));
    }
    assert_eq!(
        replies,
        vec![
            "got:a#1",
            "flip-ack#2",
            "got:b#3",
            "unflip-ack#4",
            "got:c#5"
        ],
        "the world's counter must be continuous across flip requests ({})",
        if interpret { "interp" } else { "native" }
    );
    drop(_guard); // kill now so the stderr file is complete
    let stderr = fa::read_to_string(&err_path).unwrap_or_default();
    let _ = fa::remove_file(&prog);
    let _ = fa::remove_file(&err_path);
    S2Run { replies, stderr }
}

fn run_kernel_scenario(port: u16, interpret: bool) {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let prog = test_tmp().join(format!("eh_kernel_{port}_{}.loft", std::process::id()));
    fa::write(
        &prog,
        format!(
            r#"
use engine_host;

struct W {{ events: integer not null, ticks: integer not null }}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      w.events = w.events + 1;
      if ev.payload == "stats" {{
        engine_host::send(ev.cid, "stats:events={{w.events}},ticks_pos={{w.ticks > 0}}");
        return;
      }}
      engine_host::broadcast("got:{{ev.payload}}#{{w.events}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1"); // hermetic fixtures
    if interpret {
        cmd.arg("--interpret");
    }
    cmd.process_group(0); // own group, so Guard can kill driver + grandchild
    let child = cmd
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));

    let ws = ws_connect(port);
    // Two round trips: handler closure capture (events counter) must advance.
    ws_send(&ws, "hello");
    assert_eq!(ws_recv(&ws), "got:hello#1");
    ws_send(&ws, "again");
    assert_eq!(ws_recv(&ws), "got:again#2");
    // Give the 10ms tick a beat, then ask for stats: ticks must be counting.
    std::thread::sleep(Duration::from_millis(100));
    ws_send(&ws, "stats");
    let stats = ws_recv(&ws);
    assert_eq!(
        stats, "stats:events=3,ticks_pos=true",
        "captures + drift-free ticks live: {stats}"
    );
    let _ = fa::remove_file(&prog);
}

/// `run_local` — the standalone windowed-host entry: the SAME client loop
/// with NO transport.  The program must tick (drift-free clock), exit via
/// `client_stop()` from inside `on_tick`, and `client_send` must honestly
/// report false (there is no peer).  Both backends: the native leg proves
/// the `n_kernel_local` typed twin + registration.
#[test]
fn run_local_ticks_and_stops_without_a_server() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let fixture = r#"use engine_host;

fn main() {
    frames = 0;
    engine_host::run_local(1000,
        fn(ev: engine_host::Event) { println("ev kind={ev.kind}"); },
        fn() {
            frames += 1;
            if frames >= 5 {
                engine_host::client_stop();
            }
        });
    sent = engine_host::client_send("1:hello");
    println("done frames={frames} sent={sent}");
}
"#;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for interpret in [true, false] {
        let prog =
            std::env::temp_dir().join(format!("eh_local_{}_{interpret}.loft", std::process::id()));
        fa::write(&prog, fixture).unwrap();
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.env("LOFT_OFFLINE", "1");
        if interpret {
            cmd.arg("--interpret");
        }
        let out = cmd
            .arg("--no-warnings")
            .arg("--lib")
            .arg(root.join("lib"))
            .arg(&prog)
            .current_dir(&root)
            .output()
            .expect("run local kernel");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("done frames=5 sent=false"),
            "interpret={interpret}: expected 5 ticks then a clean stop, got:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = fa::remove_file(&prog);
    }
}

/// The K2 flow-back trio: `post` (a local event reaches `on_event` with
/// `cid: -1` — window input as the events class), the listener's `stop()`
/// (`run` returns — the windowed listener's window-close exit), and the
/// listener loop's per-turn `kernel_frame()` riding every turn (a no-op on
/// native; exercised by the loop completing).  One self-stopping program per
/// role, both backends.
// @speed 1.3
#[test]
fn post_and_stop_in_both_roles() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    // `head`: the boot call up to the tick arg (run_local takes no port;
    // run listens).  `exit`: client_stop leaves the connector loop, stop
    // the listener loop.
    let shape = |head: &str, exit: &str| {
        format!(
            r#"use engine_host;

fn main() {{
    frames = 0;
    got = "";
    engine_host::{head},
        fn(ev: engine_host::Event) {{
            got = "{{got}}[{{ev.cid}}:{{ev.kind}}:{{ev.payload}}]";
        }},
        fn() {{
            frames += 1;
            if frames == 2 {{
                engine_host::post("K:input");
            }}
            if frames >= 4 {{
                engine_host::{exit}();
            }}
        }});
    println("done frames={{frames}} got={{got}}");
}}
"#
        )
    };
    let local = shape("run_local(1000", "client_stop");
    // Through `bind_port` like every other server test in this file: a hard-coded port
    // cannot be moved by `LOFT_TEST_PORT_OFFSET`, so a second checkout — or any other
    // process on the box that happens to hold it — fails this test with "cannot listen
    // on port …" and nothing pointing at the port as the cause.  A base of its own: one
    // shared with another test (s4 held 18099) is one port for both under `cargo test`,
    // whose single process resolves a base once, and a race under nextest.
    let listener = shape(&format!("run({}, 1000", common::bind_port(18101)), "stop");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for (tag, src) in [("local", &local), ("listener", &listener)] {
        for interpret in [true, false] {
            let prog = std::env::temp_dir().join(format!(
                "eh_post_{tag}_{}_{interpret}.loft",
                std::process::id()
            ));
            fa::write(&prog, src).unwrap();
            let mut cmd = loft::platform::process::harness_command(loft_bin());
            cmd.env("LOFT_OFFLINE", "1");
            if interpret {
                cmd.arg("--interpret");
            }
            let out = cmd
                .arg("--no-warnings")
                .arg("--lib")
                .arg(root.join("lib"))
                .arg(&prog)
                .current_dir(&root)
                .output()
                .expect("run kernel role");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                stdout.contains("done frames=4 got=[-1:1:K:input]"),
                "{tag} interpret={interpret}: post must arrive with local origin, \
                 then the loop must stop, got:\n{stdout}\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let _ = fa::remove_file(&prog);
        }
    }
}

/// @PLN18 08-S5, LOCAL role (#352) — the build swap completes for a
/// `run_local` (windowed, transportless) program: the snapshot/ready
/// protocol is file-based, so "serving" for a local kernel is BOOTED
/// (`local_init` touches the ready file).  The whole cycle in one run:
/// rebuild → swap_start → the new incarnation restores the world
/// (`RESUMED`) → the old loop exits with `swap_retired() == true` → the
/// resumed process runs on and exits by itself.  The first incarnation's loop allows 400 ticks
/// (8 s) for the rebuild, which parses (its world check is the parser's): under a loaded
/// machine 100 ticks did not cover it, and the cell failed with nothing wrong in the swap.  The
/// resumed one stops at its first tick, so a quick machine pays nothing for the margin.
// @speed 2.8
#[test]
fn s5_local_swap_hands_over() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let _hygiene = S5Hygiene("eh_s5local".to_string(), None);
    let fixture = r#"use engine_host;

struct World { ticks: integer, gen: integer }

fn main() {
    w = World { ticks: 0, gen: 1 };
    resumed = engine_host::swap_world(w);
    if resumed {
        println("RESUMED ticks={w.ticks}");
        w.gen += 1;
    }
    started = false;
    swapped = false;
    engine_host::run_local(20000,
        fn(ev: engine_host::Event) {},
        fn() {
            w.ticks += 1;
            if w.ticks == 5 && !started && w.gen == 1 {
                started = engine_host::rebuild_start();
            }
            if started && !swapped && engine_host::rebuild_status() == 2 {
                swapped = engine_host::swap_start(engine_host::rebuild_artifact());
            }
            if w.ticks >= 400 || w.gen > 1 {
                engine_host::client_stop();
            }
        });
    println("exited gen={w.gen} retired={engine_host::swap_retired()}");
}
"#;
    let prog = std::env::temp_dir().join(format!("eh_s5local_{}.loft", std::process::id()));
    fa::write(&prog, fixture).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = loft::platform::process::harness_command(loft_bin())
        .env("LOFT_OFFLINE", "1")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .output()
        .expect("run local swap cycle");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.contains("RESUMED"),
        "the new incarnation must restore the world (#352).\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("exited gen=1 retired=true"),
        "the OLD local loop must observe the handover (#352).\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("exited gen=2 retired=false"),
        "the resumed incarnation must run on and exit by itself.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let _ = fa::remove_file(&prog);
}

/// @PLN18 08-S5, LOCAL role, on the C backend: the same cycle as its twin above with every
/// incarnation a C build, and the same margin for the rebuild, which also writes the whole C
/// unit for its cache key.
#[test]
fn s5_c_local_swap_hands_over() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let _hygiene = S5Hygiene("eh_s5clocal".to_string(), None);
    let fixture = r#"use engine_host;

struct World { ticks: integer, gen: integer }

fn main() {
    w = World { ticks: 0, gen: 1 };
    resumed = engine_host::swap_world(w);
    if resumed {
        println("RESUMED ticks={w.ticks}");
        w.gen += 1;
    }
    started = false;
    swapped = false;
    engine_host::run_local(20000,
        fn(ev: engine_host::Event) {},
        fn() {
            w.ticks += 1;
            if w.ticks == 5 && !started && w.gen == 1 {
                started = engine_host::rebuild_start();
            }
            if started && !swapped && engine_host::rebuild_status() == 2 {
                swapped = engine_host::swap_start(engine_host::rebuild_artifact());
            }
            if w.ticks >= 400 || w.gen > 1 {
                engine_host::client_stop();
            }
        });
    println("exited gen={w.gen} retired={engine_host::swap_retired()}");
}
"#;
    let prog = std::env::temp_dir().join(format!("eh_s5clocal_{}.loft", std::process::id()));
    fa::write(&prog, fixture).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = loft::platform::process::harness_command(loft_bin())
        .env("LOFT_OFFLINE", "1")
        .arg("--no-warnings")
        .arg("--native-c")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .output()
        .expect("run local swap cycle");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.contains("RESUMED"),
        "the new incarnation must restore the world (#352).\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("exited gen=1 retired=true"),
        "the OLD local loop must observe the handover (#352).\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("exited gen=2 retired=false"),
        "the resumed incarnation must run on and exit by itself.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let _ = fa::remove_file(&prog);
}

/// F11-3 regression — `parallel_ctx` is program-scoped: a re-entered
/// dispatch's completion must NOT tear it down.  Before the fix,
/// `State::resume()` cleared the ctx the live-dispatch host wired at boot,
/// so the SECOND call of a flipped fn using `par_*` panicked in
/// `n_parallel_*`'s expect ("called outside State::execute()") and the
/// kernel died.  Three pings — each runs `par_fold` inside the flipped fn.
#[test]
fn s2_flipped_fn_with_par_survives_repeat_dispatch() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let port = common::bind_port(18121);
    let prog = test_tmp().join(format!("eh_f11par_{port}_{}.loft", std::process::id()));
    fa::write(
        &prog,
        format!(
            r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
fn add_two(a: integer, b: integer) -> integer {{ a + b }}
fn bump_events(w: W) -> integer {{
  items: vector<integer> = [10, 20, 30, 40];
  s = par_fold(items, 0, add_two, 2);
  w.events = w.events + 1;
  w.events * 1000 + s
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = bump_events(w);
      engine_host::send(ev.cid, "got:{{ev.payload}}#{{n}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1")
        .env("LOFT_LIVE_RELOAD", "1")
        .env("LOFT_LIVE_FLIP", "1")
        .env("LOFT_FLIP_FNS", "bump_events");
    cmd.process_group(0);
    let child = cmd
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn kernel");
    let _guard = Guard(Some(child));

    let ws = ws_connect(port);
    for i in 1..=3i64 {
        ws_send(&ws, "p");
        let r = ws_recv(&ws);
        // events*1000 + par sum (10+20+30+40): 1100, 2100, 3100.
        assert_eq!(
            r,
            format!("got:p#{}", i * 1000 + 100),
            "dispatch {i} (par_fold inside the flipped fn) must keep working"
        );
    }
    let _ = fa::remove_file(&prog);
}

// @PLN98 — the debugger driven THROUGH A GAME-SERVER SETUP: a running engine_host
// kernel (the server) on the interpreter (`@C170`), debugged over the SAME WebSocket a
// client connects on, via the REAL `D!:` control channel (debug_cmd_dispatch +
// debug_pause_loop). A client sets a breakpoint on a game fn; a game event
// triggers it; the server PAUSES (`D:hit` carries the live frame); the client evals
// a frame local and resumes; the game continues with the right result. This is the
// server-side of the browser relay, end-to-end on loopback — no browser needed.
#[test]
fn debugger_drives_a_running_game_server_over_websocket() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let port = common::bind_port(19312);
    let prog = test_tmp().join(format!("eh_dbg_{port}_{}.loft", std::process::id()));
    fa::write(
        &prog,
        format!(
            r#"
use engine_host;
struct W {{ events: integer not null, ticks: integer not null }}
fn hit_me(w: W, delta: integer) -> integer {{
  w.events = w.events + delta;
  w.events
}}
fn main() {{
  w = W {{ events: 0, ticks: 0 }};
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      n = hit_me(w, 7);
      engine_host::broadcast("got#{{n}}");
    }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1")
        .env("LOFT_DEBUG_CONTROL", "1")
        .env("LOFT_DEBUG_TOKEN", TEST_TOKEN)
        .process_group(0)
        .arg("--interpret")
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = cmd.spawn().expect("spawn kernel");
    let _guard = Guard(Some(child));

    let ws = ws_connect(port);
    let recv_until = |ws: &TcpStream, needle: &str| -> String {
        let deadline = vm_deadline(15);
        loop {
            let m = ws_recv(ws);
            if m.contains(needle) {
                return m;
            }
            assert!(
                Instant::now() < deadline,
                "never saw {needle:?} on the debug channel"
            );
        }
    };

    // Set a breakpoint on the flipped game fn over the D!: control channel.
    ws_send(&ws, "D!:bp hit_me");
    recv_until(&ws, "D:ok bp hit_me");
    // A game event triggers hit_me -> the SERVER pauses at the breakpoint, and the
    // `D:hit` frame carries the live frame's locals (delta the caller passed).
    ws_send(&ws, "p");
    let hit = recv_until(&ws, "D:hit");
    assert!(
        hit.contains("hit_me") && hit.contains("delta=7"),
        "server paused with the live frame (delta=7): {hit}"
    );
    // Eval a frame local over the paused server, then resume.
    ws_send(&ws, "D!:eval delta");
    assert!(
        recv_until(&ws, "D:eval").contains("delta=7"),
        "eval delta == 7 over the paused game server"
    );
    ws_send(&ws, "D!:resume");
    recv_until(&ws, "D:resumed");
    // The game RESUMED and ran to the broadcast with the right result.
    assert!(
        recv_until(&ws, "got#").contains("got#7"),
        "the game continued after resume with got#7"
    );
    let _ = fa::remove_file(&prog);
}

// @PLN98 P3.4 (item 2) — the SERVER per-name debug RELAY: an agent debugs a
// SEPARATE named client THROUGH the game server, over the WebSockets both hold.
// A client registers `D!:iam <name>`; the agent sends `D!:@<name>:<cmd>`; the
// server forwards `D!:<cmd>` to that client's socket and relays the client's
// `D!:reply <msg>` back to the agent. This is the agent->server->client hop the
// browser debugger needs (the client half is verified on wasm; here the client is
// a native WS peer standing in for it).
#[test]
fn server_relays_debug_frames_to_a_named_client() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    let port = common::bind_port(19318);
    let prog = test_tmp().join(format!("eh_relay_{port}_{}.loft", std::process::id()));
    fa::write(
        &prog,
        format!(
            r#"
use engine_host;
struct W {{ ticks: integer not null }}
fn main() {{
  w = W {{ ticks: 0 }};
  engine_host::run({port}, 100000,
    fn(ev: engine_host::Event) {{ if ev.kind != 1 {{ return; }} }},
    fn() {{ w.ticks = w.ticks + 1; }});
}}
"#
        ),
    )
    .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    cmd.env("LOFT_OFFLINE", "1")
        .env("LOFT_DEBUG_CONTROL", "1")
        .env("LOFT_DEBUG_TOKEN", TEST_TOKEN)
        .process_group(0)
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = cmd.spawn().expect("spawn kernel");
    let _guard = Guard(Some(child));

    let recv_until = |ws: &TcpStream, needle: &str| -> String {
        let deadline = vm_deadline(15);
        loop {
            let m = ws_recv(ws);
            if m.contains(needle) {
                return m;
            }
            assert!(Instant::now() < deadline, "never saw {needle:?}");
        }
    };

    // The CLIENT (standing in for the browser) registers its debug name.
    let client = ws_connect(port);
    ws_send(&client, "D!:iam alice");
    recv_until(&client, "D:registered alice");

    // The AGENT forwards a debug command addressed to that client BY NAME.
    let agent = ws_connect(port);
    ws_send(&agent, "D!:@alice:bp tick");
    recv_until(&agent, "D:relayed alice"); // the server accepted + forwarded

    // The client receives the FORWARDED frame and answers with a D:reply, which
    // the server routes back to the agent.
    let fwd = recv_until(&client, "D!:bp tick");
    assert!(
        fwd.contains("D!:bp tick"),
        "client got the forwarded frame: {fwd}"
    );
    ws_send(&client, "D!:reply D:ok bp tick applied-at-client");
    let relayed = recv_until(&agent, "applied-at-client");
    assert!(
        relayed.contains("D:ok bp tick applied-at-client"),
        "the client's reply was relayed back to the agent: {relayed}"
    );
    let _ = fa::remove_file(&prog);
}

// ── The browser kernel's native registry ────────────────────────────────────
//
// `KERNEL_FUNCTIONS_WASM` is a hand-maintained list, and what it registers has to agree with
// two other things nothing was checking: the implementations beside it, and the natives the
// shared loop calls.  loft#1189 was one defect of each kind — `n_kernel_client_event_status`
// was implemented in `engine_host::browser` and never listed, and `n_kernel_swap_step` was
// called by `client_loop` on every turn and neither implemented nor listed.  Both showed up
// only as a panicking stub inside a browser page, and the committed bundle was old enough to
// predate them, so the browser tests never saw either.
//
// The two guards below are exact — a name is in a list or it is not — rather than a call-graph
// walk, which over-approximates: followed transitively from the client roots it reaches the
// SERVER family through the role-generic wrappers and would demand `n_kernel_listen` be
// registered for a browser.

/// The `#native` symbol each `fn name(...)` in the lib maps to, plus each `pub fn n_*` the
/// browser module defines and each name `KERNEL_FUNCTIONS_WASM` registers.
fn browser_kernel_sources() -> (String, String, String) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    (
        fa::read_to_string(root.join("lib/engine_host/src/engine_host.loft"))
            .expect("engine_host.loft"),
        fa::read_to_string(root.join("src/engine_host.rs")).expect("engine_host.rs"),
        fa::read_to_string(root.join("src/native.rs")).expect("native.rs"),
    )
}

/// The names `KERNEL_FUNCTIONS_WASM` registers, read out of the source text.
///
/// The table is `cfg(target_arch = "wasm32")`, so a host test cannot look at the value — the
/// text is the only view of it from here.
fn registered_for_wasm(native_rs: &str) -> std::collections::HashSet<String> {
    let start = native_rs
        .find("pub const KERNEL_FUNCTIONS_WASM")
        .expect("KERNEL_FUNCTIONS_WASM");
    let end = native_rs[start..].find("\n];").expect("end of the table") + start;
    native_rs[start..end]
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| s.starts_with("n_"))
        .map(str::to_string)
        .collect()
}

#[test]
fn every_browser_kernel_native_is_registered_for_wasm() {
    let (_, engine_host_rs, native_rs) = browser_kernel_sources();
    let registered = registered_for_wasm(&native_rs);
    let open = engine_host_rs
        .find("\npub mod browser {")
        .expect("`pub mod browser`");
    // The module ends at the first `}` in column zero after it — every item inside is
    // indented.  Without the bound this read on past the module and collected the NATIVE and
    // codegen implementations that follow it, which a browser build has no business with.
    let close = engine_host_rs[open + 1..]
        .find("\n}")
        .map_or(engine_host_rs.len(), |i| open + 1 + i);
    let module = &engine_host_rs[open..close];
    // The module's own items are indented four spaces; anything deeper belongs to a nested
    // block and anything at column zero is past its closing brace.
    let mut missing = Vec::new();
    for line in module.lines() {
        let Some(rest) = line.strip_prefix("    pub fn n_") else {
            continue;
        };
        let Some(name) = rest.split('(').next().map(str::trim) else {
            continue;
        };
        let sym = format!("n_{name}");
        if !registered.contains(&sym) {
            missing.push(sym);
        }
    }
    assert!(
        missing.is_empty(),
        "`engine_host::browser` implements {missing:?} and `KERNEL_FUNCTIONS_WASM` does not \
         register them — a browser page reaches the panicking stub instead (loft#1189).  Add \
         each to the table in src/native.rs, or delete the implementation."
    );
}

#[test]
fn the_shared_client_loop_calls_only_natives_the_browser_kernel_has() {
    let (lib, _, native_rs) = browser_kernel_sources();
    let registered = registered_for_wasm(&native_rs);
    // The natives the lib declares, by loft name: `fn kernel_x(…) -> τ;` followed by `#native`
    // (with an explicit symbol, or `n_` + the name).
    let lines: Vec<&str> = lib.lines().collect();
    let mut symbol_of: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t != "#native" && !t.starts_with("#native \"") {
            continue;
        }
        let explicit = t
            .strip_prefix("#native \"")
            .and_then(|r| r.split('"').next());
        let Some(decl) = lines[..i].iter().rev().find_map(|l| {
            let l = l.trim_start();
            let l = l.strip_prefix("pub ").unwrap_or(l);
            l.strip_prefix("fn ").and_then(|r| r.split('(').next())
        }) else {
            continue;
        };
        symbol_of.insert(
            decl,
            explicit.map_or_else(|| format!("n_{decl}"), str::to_string),
        );
    }
    // `client_loop` is THE loop every browser page runs, and its body is scanned directly
    // rather than followed transitively: what it calls itself is exactly what a page reaches
    // on every turn, and it is decidable without guessing.
    let start = lib
        .find("fn client_loop(")
        .expect("`client_loop` in engine_host.loft");
    let body = &lib[start..];
    let end = body
        .find("\nfn ")
        .or_else(|| body.find("\npub fn "))
        .unwrap_or(body.len());
    let body = &body[..end];
    // A call is the name at a word boundary: a bare `contains` reported `client_loop` calling
    // `sync_next` because it calls `client_sync_next`, and the guard's whole value is that its
    // failures mean something.
    let calls = |name: &str| {
        let needle = format!("{name}(");
        body.match_indices(&needle).any(|(at, _)| {
            at == 0
                || !body[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    };
    let mut missing = Vec::new();
    for (name, sym) in &symbol_of {
        if !calls(name) {
            continue;
        }
        // A text-returning native is dispatched under its `_dest` variant (see
        // `state::codegen`'s `_dest` list), so either spelling counts as supplied.
        if !registered.contains(sym) && !registered.contains(&format!("{sym}_dest")) {
            missing.push(sym.clone());
        }
    }
    missing.sort();
    assert!(
        missing.is_empty(),
        "`client_loop` calls {missing:?} and the browser kernel does not supply them — every \
         browser page running `run_client` / `run_local` reaches the panicking stub on its \
         first turn (loft#1189).  Implement each in `engine_host::browser` and register it in \
         `KERNEL_FUNCTIONS_WASM`."
    );
}

// Guards the finding written up in doc/security/2026-11-debug-channel-run-token.md.
/// `@C172` — on the game port, a debug command acts only for a peer whose opening request named
/// this run's token: one without it, and one naming another token, play the game and get no
/// answer to the same command an agent with it is answered.  Both backends: the interpreter's
/// kernel and the C build's.
#[test]
fn an_agent_command_on_the_game_port_needs_the_runs_token() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: release loft not built");
        return;
    }
    for (base, interpret) in [(18170, true), (18172, false)] {
        let port = common::bind_port(base);
        let prog = test_tmp().join(format!("eh_token_{port}_{}.loft", std::process::id()));
        fa::write(
            &prog,
            format!(
                r#"
use engine_host;
fn main() {{
  engine_host::run({port}, 10000,
    fn(ev: engine_host::Event) {{
      if ev.kind != 1 {{ return; }}
      engine_host::send(ev.cid, "got:{{ev.payload}}");
    }},
    fn() {{ }});
}}
"#
            ),
        )
        .unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut cmd = loft::platform::process::harness_command(loft_bin());
        cmd.env("LOFT_OFFLINE", "1")
            .env("LOFT_DEBUG_CONTROL", "1")
            .env("LOFT_DEBUG_TOKEN", TEST_TOKEN);
        if interpret {
            cmd.arg("--interpret");
        }
        cmd.process_group(0);
        let child = cmd
            .arg("--no-warnings")
            .arg("--lib")
            .arg(root.join("lib"))
            .arg(&prog)
            .current_dir(&root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kernel");
        let _guard = Guard(Some(child));
        let leg = if interpret { "interpreter" } else { "C" };
        let agent = ws_connect(port);
        for target in ["/ws", OTHER_TOKEN] {
            let peer = ws_connect_target(port, target);
            ws_send(&peer, "D!:bp nothing_here");
            ws_send(&peer, "hello");
            // The game's answer to `hello` comes after whatever the command drew.
            assert_eq!(
                ws_recv(&peer),
                "got:hello",
                "{leg}: a peer at {target} is answered by the game, not the debugger"
            );
        }
        ws_send(&agent, "D!:bp nothing_here");
        let reply = ws_recv(&agent);
        assert!(
            reply.starts_with("D:"),
            "{leg}: the agent with the run's token is answered: {reply}"
        );
        let _ = fa::remove_file(&prog);
    }
}

// Guards the finding written up in doc/security/2026-11-engine-host-frame-deadline.md.
/// The kernel serves every peer from one thread, so a message gets a budget of its own once
/// its first bytes are in: five seconds for an upgrade request's head and for a frame.  A peer
/// that sends one byte per read, each well inside the read timeout, is dropped when the budget
/// is spent, and the peers behind it are served from then on.  Two such peers, each dripping
/// for about fifteen seconds, are measured by how long a well-behaved peer waits for its answer
/// meanwhile: about five seconds with the budget, the whole drip without one.  Both kernels:
/// the interpreter's (`src/engine_host.rs`) and the compiled program's (`src/c/loft_engine.h`).
///
/// @falsified-at: 5dca7ca2f — by hand, each kernel apart: the frame budget made 500 s →
/// the next peer waited 18 s; the upgrade head's budget made 100× → it waited 20 s.
#[test]
fn a_message_that_trickles_in_holds_the_kernel_no_longer_than_its_budget() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: loft not built");
        return;
    }
    for (base, interpret) in [(18190, true), (18191, false)] {
        let leg = if interpret { "interpreter" } else { "C" };
        let port = common::bind_port(base);
        let (_guard, prog) = echo_kernel(port, interpret);
        let peer = ws_connect(port);
        ws_send(&peer, "ready");
        assert_eq!(ws_recv(&peer), "got:ready", "{leg}: the kernel answers");

        // A frame: its two header bytes at once (the kernel starts reading it), then a
        // 3000-byte masked payload one byte per 5 ms, where a read waits 20 ms.
        let slow = ws_connect(port);
        let mut frame = vec![0x81u8, 0x80 | 126];
        frame.extend(3000u16.to_be_bytes());
        frame.extend([1u8, 2, 3, 4]);
        frame.extend(std::iter::repeat_n(b'x' ^ 1, 3000));
        let waited = trickle_while_asking(&slow, &frame, Duration::from_millis(5), &peer, "f");
        assert!(
            waited < Duration::from_secs(10),
            "{leg}: a frame still arriving after five seconds is dropped, and the next peer \
             is answered then; it waited {waited:?}"
        );

        // An upgrade request's head, one byte per 100 ms, where a read waits 500 ms.
        let raw = TcpStream::connect(("127.0.0.1", port)).expect("the kernel listens");
        let mut head = b"GET /ws HTTP/1.1\r\nHost: localhost\r\nX-Pad: ".to_vec();
        head.extend(std::iter::repeat_n(b'a', 150));
        let waited = trickle_while_asking(&raw, &head, Duration::from_millis(100), &peer, "h");
        assert!(
            waited < Duration::from_secs(10),
            "{leg}: an upgrade request still arriving after five seconds is dropped, and the \
             next peer is answered then; it waited {waited:?}"
        );
        let _ = fa::remove_file(&prog);
    }
}

/// One pump reads at most a budget of frames and bytes from one peer, and the event queue has a
/// ceiling past which a pump reads no more: frames past either wait in the socket, where TCP's
/// window slows the peer that sends them.  A peer streaming small frames as fast as the socket
/// takes them therefore neither holds the pump nor grows the queue: a well-behaved peer asking
/// meanwhile is answered within a pump or two, where without the budget its question waits
/// behind the whole flood.  Both kernels.
///
/// @falsified-at: f2e6275461 — by hand, the four budget numbers set to the type's maximum on
/// both kernels: the interpreter's peer waited 48 s.  The C kernel on the control 5ea498bc26,
/// flooded by the same frames: one pump held the loop 9 s of an 8 s flood, at 2.09 GB.
#[test]
fn a_peer_streaming_frames_does_not_hold_the_pump() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: loft not built");
        return;
    }
    for (base, interpret) in [(18194, true), (18195, false)] {
        let leg = if interpret { "interpreter" } else { "C" };
        let port = common::bind_port(base);
        let (_guard, prog) = echo_kernel(port, interpret);
        let peer = ws_connect(port);
        ws_send(&peer, "ready");
        assert_eq!(ws_recv(&peer), "got:ready", "{leg}: the kernel answers");

        let flood = ws_connect(port);
        let mut drain = flood.try_clone().expect("a second handle");
        let draining = std::thread::spawn(move || {
            let mut sink = [0u8; 65536];
            while drain.read(&mut sink).is_ok_and(|n| n > 0) {}
        });
        let mut pour = flood.try_clone().expect("a third handle");
        let pouring = std::thread::spawn(move || {
            let mut frame = vec![0x81u8, 0x80 | 100, 0, 0, 0, 0];
            frame.extend([b'x'; 100]);
            let chunk = frame.repeat(1000);
            let end = Instant::now() + Duration::from_secs(6);
            while Instant::now() < end && pour.write_all(&chunk).is_ok() {}
        });
        std::thread::sleep(Duration::from_millis(500));
        let asked = Instant::now();
        peer.set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        ws_send(&peer, "q");
        assert_eq!(ws_recv(&peer), "got:q", "{leg}: the peer is answered");
        let waited = asked.elapsed();
        let _ = pouring.join();
        let _ = flood.shutdown(std::net::Shutdown::Both);
        let _ = draining.join();
        assert!(
            waited < Duration::from_secs(3),
            "{leg}: a peer asking while another streams frames is answered within a pump or \
             two; it waited {waited:?}"
        );
        let _ = fa::remove_file(&prog);
    }
}

/// A kernel that answers every peer message `m` with `got:m` to that peer, on `port`: the
/// interpreter's or the C.  Answers its guard and the program file.
fn echo_kernel(port: u16, interpret: bool) -> (Guard, PathBuf) {
    let prog = test_tmp().join(format!("eh_trickle_{port}_{}.loft", std::process::id()));
    fa::write(
        &prog,
        r#"use engine_host;

fn main() {
  engine_host::run((env_variable("EH_PORT") ?? "0") as integer ?? 0, 100,
    fn(ev: engine_host::Event) {
      if ev.kind == 1 { engine_host::send(ev.cid, "got:{ev.payload}"); }
    },
    fn() {});
}
"#,
    )
    .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut cmd = loft::platform::process::harness_command(loft_bin());
    if interpret {
        cmd.arg("--interpret");
    }
    cmd.process_group(0);
    let child = cmd
        .env("LOFT_OFFLINE", "1")
        .env("EH_PORT", port.to_string())
        .arg("--no-warnings")
        .arg("--lib")
        .arg(root.join("lib"))
        .arg(&prog)
        .current_dir(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn kernel");
    (Guard(Some(child)), prog)
}

// Guards the finding written up in doc/security/2026-11-tls-ssh-and-websocket-floors.md.
/// A client's frame must be masked (RFC 6455 § 5.1): the kernel closes a connection whose
/// client sends an unmasked one, and does not take its payload as a message, where a masked
/// one is answered and the kernel serves on.  Both kernels.
///
/// @falsified-at: 73a36d058 — by hand, each kernel apart: the `from_client && !masked`
/// refusal disabled → `got:unmaskd` came back.
#[test]
fn an_unmasked_client_frame_closes_the_connection() {
    if !fa::exists(loft_bin()) {
        eprintln!("skipping: loft not built");
        return;
    }
    for (base, interpret) in [(18192, true), (18193, false)] {
        let leg = if interpret { "interpreter" } else { "C" };
        let port = common::bind_port(base);
        let (_guard, prog) = echo_kernel(port, interpret);
        let peer = ws_connect(port);
        ws_send(&peer, "masked");
        assert_eq!(
            ws_recv(&peer),
            "got:masked",
            "{leg}: a masked frame is answered"
        );
        let mut bare = ws_connect(port);
        bare.write_all(&[0x81, 7, b'u', b'n', b'm', b'a', b's', b'k', b'd'])
            .unwrap();
        let mut rest = Vec::new();
        let _ = bare.read_to_end(&mut rest);
        assert!(
            !String::from_utf8_lossy(&rest).contains("got:unmaskd"),
            "{leg}: an unmasked client frame is not taken as a message: {rest:02x?}"
        );
        // The kernel goes on serving the peer that keeps to the protocol.
        ws_send(&peer, "after");
        assert_eq!(ws_recv(&peer), "got:after", "{leg}: the kernel serves on");
        let _ = fa::remove_file(&prog);
    }
}

/// Send `msg` on `slow`, its first two bytes at once and the rest one byte per `gap` until the
/// kernel closes the connection; meanwhile ask `peer` a question.  Answers how long the answer
/// took.
fn trickle_while_asking(
    slow: &TcpStream,
    msg: &[u8],
    gap: Duration,
    peer: &TcpStream,
    question: &str,
) -> Duration {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut drip = slow.try_clone().expect("a second handle");
    let msg = msg.to_vec();
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let stopped = std::sync::Arc::clone(&stop);
    let dripping = std::thread::spawn(move || {
        if drip.write_all(&msg[..2]).is_err() {
            return;
        }
        for b in &msg[2..] {
            if stopped.load(Ordering::Relaxed) || drip.write_all(&[*b]).is_err() {
                return;
            }
            std::thread::sleep(gap);
        }
    });
    // The kernel is inside the message once its first bytes are read.
    std::thread::sleep(Duration::from_millis(300));
    let asked = Instant::now();
    peer.set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    ws_send(peer, question);
    assert_eq!(ws_recv(peer), format!("got:{question}"));
    let waited = asked.elapsed();
    stop.store(true, Ordering::Relaxed);
    let _ = dripping.join();
    waited
}

/// @PLN249, @PLN196 step 8 — a live rebuild of a program built per file builds per file, and
/// its world check asks the program's types.  The rebuild is a `--check --native` of the
/// program's source, which builds as a run of it builds: in a fresh directory it leaves the
/// per-file state a run leaves.  Its library files are built in processes of their own, which
/// parse no program, so the running world's layout (`LOFT_CHECK_WORLD`) is the program
/// process's to check: a library job that checked it refused every world, and the swap was
/// never offered.  Answers by hand: the first incarnation asks for a rebuild at tick 5 and
/// swaps when it is ready, the second restores the world (`RESUMED`), counts a generation and
/// stops at once; the first observes its retirement.
/// @falsified-at 94c61f775e two ways: a check kept whole (`!check_only` back in the per-file
/// decision) leaves no per-file state; a library job handed `LOFT_CHECK_WORLD` refuses the world,
/// and the first incarnation runs out its 400 ticks unswapped.
/// It sits with the other swap cells: the build swap is a POSIX host's (`LOFT_SW_CAN` in
/// loft_engine.h), and this file is built on unix only.
#[test]
fn a_live_rebuild_builds_per_file_and_checks_the_world_in_the_program() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("loft-per-file-swap-{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).unwrap();
    fa::write(
        dir.join("main.loft"),
        "use engine_host;

struct World { ticks: integer, gen: integer }

fn main() {
    w = World { ticks: 0, gen: 1 };
    if engine_host::swap_world(w) {
        println(\"RESUMED\");
        w.gen += 1;
    }
    started = false;
    swapped = false;
    engine_host::run_local(20000,
        fn(ev: engine_host::Event) {},
        fn() {
            w.ticks += 1;
            if w.ticks == 5 && !started && w.gen == 1 {
                started = engine_host::rebuild_start();
            }
            if started && !swapped && engine_host::rebuild_status() == 2 {
                swapped = engine_host::swap_start(engine_host::rebuild_artifact());
            }
            if w.ticks >= 400 || w.gen > 1 {
                engine_host::client_stop();
            }
        });
    println(\"exited gen={w.gen} retired={engine_host::swap_retired()}\");
}
",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let mut cmd = loft::platform::process::harness_command(loft);
        cmd.current_dir(&dir)
            .env("LOFT_PER_FILE", "1")
            .env("LOFT_OFFLINE", "1")
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .arg("--no-warnings")
            .arg("--lib")
            .arg(root.join("lib"))
            .args(args)
            .arg("main.loft");
        cmd.output().expect("run loft")
    };
    let checked = run(&["--check", "--native"]);
    assert!(
        checked.status.success(),
        "the check: {}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert!(
        fa::is_dir(dir.join(".loft/per-file/main")),
        "a check builds per file"
    );
    let out = run(&[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.contains("RESUMED") && stdout.contains("exited gen=1 retired=true"),
        "the swap: {stdout}\n{stderr}"
    );
    let _ = fa::remove_dir_all(&dir);
}
