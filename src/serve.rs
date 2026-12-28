// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I83 — Dev server (--serve / --rpc)

//! @PLN16 M5e slice 1 — the **`--serve` foundation**: a local HTTP + WebSocket server
//! that puts the debugger's wire protocol ([`crate::rpc`]) in a browser.  `GET /` returns
//! a minimal shell (the file's source + a **Run** button + a **Program** console); the
//! shell opens a WebSocket and drives the *same* protocol the `--rpc` stdio server does —
//! one JSON request per text frame, one engine method per request ([`crate::rpc::handle`]).
//! Program `print` rides the same capture as `--rpc` ([`crate::repl::ReplSession::capture_begin`])
//! and streams back as `output` events, so it never collides with the protocol traffic.
//!
//! The transport is the only new thing here: the engine, the protocol, and the message
//! set are unchanged (PROTOCOL.md's invariant — "one protocol, many transports").  Later
//! M5e slices add panels (compiler console, editor, gutter breakpoints) on the same shell
//! and messages; the live game loop (slice 6) is why this is a WebSocket, not request/
//! response — it needs bidirectional server-push a `POST` round-trip can't give.
//!
//! Scope (slice 1): one browser, one debug session, served single-threaded (each
//! connection handled to completion).  Bound to `127.0.0.1` — the data and the engine stay
//! on the machine, reached remotely only via an explicit SSH port-forward (the `make view`
//! shape).

use crate::repl::ReplSession;
use crate::ws_handshake::ws_accept_key;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

/// Run the browser debug server on `127.0.0.1:port` for `file`, until the process is
/// killed.  The shell shows `file`'s source and `launch`es it; **Run** executes it and
/// streams its output.
///
/// # Errors
/// Returns an I/O error if the port can't be bound.
pub fn run_serve(
    stdlib_dir: &str,
    lib_dirs: &[String],
    port: u16,
    file: &str,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let source = crate::file_access::read_to_string(file).unwrap_or_default();
    let shell = render_shell(file, &source);
    // One session for the lifetime of the server (slice 1 is single-session); program
    // output is captured into `output` events, not printed, exactly as `--rpc` does.
    // `lib_dirs` are the `--lib` import paths so the served file can `use` libraries.
    let mut session = ReplSession::new_with_libs(stdlib_dir, lib_dirs)?;
    session.debug_stepping(true);
    session.set_workspace_file(file); // slice 3 — the editor may save back to this one file
    // Program output is captured into `output` events rather than printed (the same sink
    // `--rpc` uses).  Unlike `--rpc` we do NOT silence the panic hook: the protocol rides
    // the WebSocket, not stdout, so a fault printing to stderr is useful server-side
    // logging, not stream corruption — and the per-request `catch_unwind` already turns it
    // into a `terminated` event for the browser.  (A global hook would also leak across the
    // process, e.g. hiding panic messages in a parallel test run.)
    session.capture_begin();
    // `@C172` — the page and its socket answer only a request that names this run's token.
    if crate::debug_token::token().is_none() {
        return Err(std::io::Error::other(
            "no random source to draw the session's token from",
        ));
    }
    eprintln!(
        "loft debug --serve: open http://127.0.0.1:{port}/{} in a browser",
        crate::debug_token::query()
    );
    for conn in crate::net_profile::accepting(&listener, "serve/accept") {
        let Ok(stream) = conn else { continue };
        // A bad connection (malformed request, abrupt close) must not take the server
        // down — drop it and keep serving.
        let _ = serve_connection(&stream, &mut session, &shell, port);
    }
    session.capture_end();
    Ok(())
}

/// Handle one TCP connection: read the request head, then either serve the shell (`GET /`),
/// run the WebSocket protocol loop (an `Upgrade: websocket` request), or 404.
fn serve_connection(
    stream: &TcpStream,
    session: &mut ReplSession,
    shell: &str,
    port: u16,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    crate::net_profile::time("serve/request_line", None, || {
        reader.read_line(&mut request_line)
    })?;
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string();
    let mut ws_key = None;
    let mut is_upgrade = false;
    // The session evaluates code with this user's file access, so it answers only a request
    // addressed to this loopback server, and an upgrade only from the page it served: any
    // site a browser has open can reach a loopback port, and names its own origin doing so.
    let mut addressed_here = false;
    let mut foreign_origin = false;
    loop {
        let mut line = String::new();
        if crate::net_profile::time("serve/header_line", None, || reader.read_line(&mut line))? == 0
        {
            break;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break; // end of headers
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "upgrade" => is_upgrade = v.trim().eq_ignore_ascii_case("websocket"),
                "sec-websocket-key" => ws_key = Some(v.trim().to_string()),
                "host" => addressed_here = crate::ws_handshake::loopback_host(v, port),
                "origin" => foreign_origin = !crate::ws_handshake::loopback_origin(v, port),
                _ => {}
            }
        }
    }
    // `@C172` — and only one that names this run's token: every process on the machine can
    // reach a loopback port, whatever account runs it.
    if !addressed_here || (is_upgrade && foreign_origin) || !crate::debug_token::admits(&path) {
        http_respond(stream, "403 Forbidden", "text/plain", b"forbidden")?;
    } else if is_upgrade && let Some(key) = ws_key {
        let accept = ws_accept_key(&key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        let mut s = stream;
        crate::net_profile::time("serve/upgrade_write", None, || s.write_all(resp.as_bytes()))?;
        ws_protocol_loop(reader, stream, session)?;
    } else if path.split('?').next() == Some("/") {
        http_respond(
            stream,
            "200 OK",
            "text/html; charset=utf-8",
            shell.as_bytes(),
        )?;
    } else {
        http_respond(stream, "404 Not Found", "text/plain", b"not found")?;
    }
    Ok(())
}

/// Write a minimal HTTP/1.1 response and close (no keep-alive — slice 1 serves the shell
/// once, then the WebSocket carries everything).
fn http_respond(stream: &TcpStream, status: &str, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let mut s = stream;
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    Ok(())
}

/// The WebSocket message loop: read one text frame (a JSON request), dispatch it through
/// the shared protocol driver, write each resulting message back as its own text frame.
/// Mirrors `rpc::run_rpc`'s NDJSON loop — same `handle()`, different framing.
fn ws_protocol_loop(
    mut reader: BufReader<&TcpStream>,
    stream: &TcpStream,
    session: &mut ReplSession,
) -> std::io::Result<()> {
    while let Some((opcode, payload)) = ws_read_frame(&mut reader)? {
        match opcode {
            0x1 => {
                // text frame — a JSON request.  Isolate a panic so one bad request can't
                // kill the connection (the engine state is the slice-1 single session).
                let line = String::from_utf8_lossy(&payload).into_owned();
                let (messages, disconnect) =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        crate::rpc::handle(session, &line)
                    }))
                    .unwrap_or_else(|_| (vec!["{\"event\":\"terminated\"}".to_string()], false));
                for m in messages {
                    ws_write_text(stream, &m)?;
                }
                if disconnect {
                    break;
                }
            }
            0x8 => break,                            // close
            0x9 => ws_write_pong(stream, &payload)?, // ping → pong
            _ => {} // ignore binary / continuation / pong in slice 1
        }
    }
    Ok(())
}

// ── WebSocket framing (RFC 6455, the subset slice 1 needs) ───────────────────────────

/// Read one WebSocket frame from a client (always masked).  Returns `(opcode, payload)`,
/// or `None` on EOF.  Handles the 7-bit, 16-bit, and 64-bit length forms.
fn ws_read_frame(reader: &mut impl BufRead) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 2];
    if read_exact_or_eof(reader, &mut head)? {
        return Ok(None);
    }
    let opcode = head[0] & 0x0F;
    let masked = head[1] & 0x80 != 0;
    let len = match head[1] & 0x7F {
        126 => {
            let mut b = [0u8; 2];
            reader.read_exact(&mut b)?;
            u64::from(u16::from_be_bytes(b))
        }
        127 => {
            let mut b = [0u8; 8];
            reader.read_exact(&mut b)?;
            u64::from_be_bytes(b)
        }
        n => u64::from(n),
    };
    // A client's frame is masked or the connection ends (RFC 6455 § 5.1).
    if !masked {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "a WebSocket client frame without a mask",
        ));
    }
    let mut mask = [0u8; 4];
    reader.read_exact(&mut mask)?;
    // A request is a line of JSON; a frame claiming more than this is not one, and its
    // length must not size an allocation.
    const MAX_FRAME: u64 = 16 * 1024 * 1024;
    if len > MAX_FRAME {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut payload = vec![0u8; usize::try_from(len).unwrap_or(0)];
    reader.read_exact(&mut payload)?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok(Some((opcode, payload)))
}

/// True when EOF was hit before filling `buf` (a clean client disconnect).
fn read_exact_or_eof(reader: &mut impl BufRead, buf: &mut [u8]) -> std::io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match crate::net_profile::time("serve/ws_read", None, || reader.read(&mut buf[filled..]))? {
            0 => return Ok(true),
            n => filled += n,
        }
    }
    Ok(false)
}

/// Write a server text frame (FIN, opcode 1, unmasked — server frames are never masked).
fn ws_write_text(stream: &TcpStream, text: &str) -> std::io::Result<()> {
    let mut frame = vec![0x81u8]; // FIN + text
    write_frame_len(&mut frame, text.len());
    frame.extend_from_slice(text.as_bytes());
    let mut s = stream;
    crate::net_profile::time("serve/ws_write", None, || s.write_all(&frame))
}

/// Reply to a ping with a pong carrying the same payload (FIN, opcode 0xA, unmasked).
fn ws_write_pong(stream: &TcpStream, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = vec![0x8Au8];
    write_frame_len(&mut frame, payload.len());
    frame.extend_from_slice(payload);
    let mut s = stream;
    s.write_all(&frame)
}

/// Append a server frame's unmasked length (the 7 / 16 / 64-bit forms).
fn write_frame_len(frame: &mut Vec<u8>, len: usize) {
    if len <= 125 {
        frame.push(len as u8);
    } else if len <= 0xFFFF {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
}

// ── the browser shell (slices 1-3: editable source + gutter, Run/Save, dual console) ──

/// Build the IDE shell for `file`: its `source` in an **editable** pane (a `<textarea>` with
/// a synced line-number gutter), Run + Save buttons, and the **dual console** — a Compiler
/// pane (diagnostics) over a Program pane (stdout).  The page opens a WebSocket, `launch`es +
/// `compile`s the file on connect, marks diagnostic lines in the gutter, and on **Save**
/// writes the buffer back (sandboxed `writeFile`) / on **Run** saves, reloads, and streams
/// the program's output.  Built by token-replacement (not `format!`) so the CSS/JS braces
/// stay literal; the source is HTML-escaped into the textarea body.
fn render_shell(file: &str, source: &str) -> String {
    SHELL_TEMPLATE
        .replace("__TITLE__", &html_escape(file))
        .replace("__FILE_JS__", &js_string(file))
        // Last: what the source itself holds is not looked through for the marks.
        .replacen("__SOURCE__", &html_escape(source), 1)
}

const SHELL_TEMPLATE: &str = include_str!("../doc/loft-debug.html.in");

/// HTML-escape `<`, `>`, `&` for embedding text in element content.
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Render `s` as a JavaScript double-quoted string literal (escaping the few characters
/// that would break out of it).
fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '<' => out.push_str("\\u003c"), // keep out of a `</script>` break
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_len_forms() {
        let mut f = Vec::new();
        write_frame_len(&mut f, 5);
        assert_eq!(f, vec![5]);
        f.clear();
        write_frame_len(&mut f, 200);
        assert_eq!(f, vec![126, 0, 200]);
        f.clear();
        write_frame_len(&mut f, 0x1_0000);
        assert_eq!(f[0], 127);
    }

    #[test]
    fn read_masked_text_frame() {
        // A client text frame "hi", masked — must unmask to "hi".
        let mask = [0xAA, 0xBB, 0xCC, 0xDD];
        let payload = [b'h' ^ mask[0], b'i' ^ mask[1]];
        let mut bytes = vec![0x81, 0x80 | 2]; // FIN+text, masked, len 2
        bytes.extend_from_slice(&mask);
        bytes.extend_from_slice(&payload);
        let mut r = std::io::Cursor::new(bytes);
        let (opcode, data) = ws_read_frame(&mut r).unwrap().unwrap();
        assert_eq!(opcode, 0x1);
        assert_eq!(data, b"hi");
    }
}
