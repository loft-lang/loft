#!/usr/bin/env node
// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Usage: node tools/web_test_server.mjs <command> <word...>
//
// Runs a command beside servers whose every answer is fixed, so that each line a program of the
// web library's natives prints is known in advance.  The command finds them in its environment:
//   WN_PORT, WN_BASE, WN_WS  http and WebSocket on one port; WN_OTHER the port of a second one
//   WN_TLS     https with the certificate of tests/fixtures/tls (SSL_CERT_FILE names its root)
//   WN_HELLO   a port that reads one ClientHello and hangs up
// What the command prints is passed on; after it stands what only the servers saw: how many pongs
// and close frames came, and whether the ClientHello offered forward-secret AEAD suites alone.
// The exit code is the command's.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import net from 'node:net';
import { fileURLToPath } from 'node:url';

const TLS = fileURLToPath(new URL('../tests/fixtures/tls/', import.meta.url));
const seen = { pongs: 0, closes: 0 };
const offered = [];

function answer(req, res, body) {
  const [, first, to] = req.url.split('/');
  const send = (code, headers, text) => {
    res.writeHead(code, { 'Content-Length': text.length, Connection: 'close', ...headers });
    res.end(text);
  };
  const echo = `http://127.0.0.1:${to}/echo`;
  switch (first) {
    case 'bin': return send(200, { 'X-Test': 'yes' }, Buffer.from([65, 0, 255, 66, 10]));
    case 'echo': return send(200, {}, Buffer.from(`${req.method} ${body} ${req.headers['x-mine'] ?? ''}`));
    case 'sized': return send(200, { 'Content-Length': 1234 }, '');
    // At and one past the ceiling a program runs under (LOFT_MAX_DOWNLOAD=2000).
    case 'fits': return send(200, {}, 'f'.repeat(2000));
    case 'over': return send(200, {}, 'o'.repeat(2001));
    case 'hop': return send(302, { Location: '/echo' }, '');
    case 'away': return send(302, { Location: echo }, '');
    case 'away307': return send(307, { Location: echo }, '');
    default: return send(404, {}, 'not here');
  }
}

// A WebSocket: `hi` is answered by a ping first and by `echo:hi` once its pong is back, another
// text by `echo:<text>`, a binary frame by itself.
function talk(req, socket) {
  const key = createHash('sha1').update(`${req.headers['sec-websocket-key']}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${key}\r\n\r\n`);
  const send = (op, text) => socket.write(Buffer.concat([Buffer.from([0x80 | op, text.length]), Buffer.from(text)]));
  let held = Buffer.alloc(0), waits = false;
  socket.on('error', () => {});
  socket.on('data', (more) => {
    held = Buffer.concat([held, more]);
    for (;;) {
      if (held.length < 2) return;
      const size = held[1] & 0x7f, masked = held[1] & 0x80;
      const from = masked ? 6 : 2;
      if (size > 125) return void socket.destroy(); // (No program here sends a longer one.)
      if (held.length < from + size) return;
      const op = held[0] & 0x0f, text = Buffer.from(held.subarray(from, from + size));
      if (masked) for (let i = 0; i < size; i++) text[i] ^= held[2 + (i % 4)];
      held = held.subarray(from + size);
      if (op === 8) { seen.closes++; socket.end(); return; }
      if (op === 10 && waits) { seen.pongs++; waits = false; send(1, 'echo:hi'); }
      if (waits) continue;
      if (op === 1 && text.toString() === 'hi') { waits = true; send(9, 'p'); }
      else if (op === 1) send(1, Buffer.concat([Buffer.from('echo:'), text]));
      else if (op === 2) send(2, text);
    }
  });
}

function web() {
  const server = http.createServer((req, res) => {
    const parts = [];
    req.on('data', (p) => parts.push(p)).on('end', () => answer(req, res, Buffer.concat(parts)));
  });
  return server.on('upgrade', talk);
}

function secure() {
  const files = { cert: readFileSync(`${TLS}server.pem`), key: readFileSync(`${TLS}server.key`) };
  return https.createServer(files, (req, res) => {
    const [, first, to] = req.url.split('/');
    const where = { stay: '/home', down: `http://127.0.0.1:${to}/echo` }[first];
    if (where) res.writeHead(302, { Location: where, 'Content-Length': 0 }).end();
    else res.writeHead(first === 'home' ? 200 : 404).end(first === 'home' ? 'secure' : '');
  });
}

function hello() {
  return net.createServer((socket) => {
    let held = Buffer.alloc(0);
    socket.on('error', () => {});
    socket.on('data', (more) => {
      held = Buffer.concat([held, more]);
      if (held.length < 5 || held.length < 5 + held.readUInt16BE(3)) return;
      // The record's head (5), the handshake's (4), the version (2), the random (32), the session.
      const at = 43 + 1 + held[43], size = held.readUInt16BE(at);
      for (let i = 0; i < size; i += 2) offered.push(held.readUInt16BE(at + 2 + i));
      socket.destroy();
    });
  });
}

const open = (server) => new Promise((done) => server.listen(0, '127.0.0.1', () => done(server.address().port)));
const [port, other, tls, reader] = await Promise.all([web(), web(), secure(), hello()].map(open));
const env = {
  ...process.env, SSL_CERT_FILE: `${TLS}ca.pem`, WN_PORT: port, WN_BASE: `http://127.0.0.1:${port}`, WN_WS: `ws://127.0.0.1:${port}`,
  WN_OTHER: other, WN_TLS: `https://127.0.0.1:${tls}`, WN_HELLO: `https://127.0.0.1:${reader}`,
};
delete env.SSL_CERT_DIR;
const [command, ...words] = process.argv.slice(2);
if (!command) { console.error('usage: web_test_server.mjs <command> <word...>'); process.exit(64); }
const code = await new Promise((done) => {
  spawn(command, words, { env, stdio: 'inherit' }).on('error', (e) => { console.error(e.message); done(127); }).on('close', done);
});
// ECDHE with AES-GCM or ChaCha20-Poly1305; the two signalling values name no cipher.
const aead = [0xc02b, 0xc02c, 0xc02f, 0xc030, 0xcca8, 0xcca9], signals = [0x00ff, 0x5600];
const ciphers = offered.filter((s) => !signals.includes(s)), weak = ciphers.filter((s) => !aead.includes(s));
console.log(`pongs ${seen.pongs} closes ${seen.closes}`);
if (ciphers.length) console.log(weak.length ? `weak suites ${weak.map((s) => s.toString(16))}` : 'forward-secret suites only');
process.exit(code ?? 1);
