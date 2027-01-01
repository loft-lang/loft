#!/usr/bin/env node
// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// tools/served_page.mjs — serve a folder on a port of its own and look at one page of it in headless Chrome, with
// tools/html_render_check.mjs.  One process holds both, so nothing keeps listening after it.
//
//   node tools/served_page.mjs <folder> <page> [--slow-fonts MS] [what html_render_check.mjs takes…]
//
// `--slow-fonts MS` answers a font file only after so long: a page that waits for its fonts is then told apart from
// one that does not, whatever the speed of the machine.
//
// It says `ok` when the page is as asked.  A Chrome that is installed and did not start is tried twice more.
// Exit: 0 as asked, 1 not, 2 when no Chrome started, 64 for a word it does not know.
import {createServer} from 'node:http';
import {readFileSync} from 'node:fs';
import {spawn} from 'node:child_process';
import {resolve, sep, extname, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';

const TYPES = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8',
  '.ttf': 'font/ttf', '.woff2': 'font/woff2', '.wav': 'audio/wav', '.png': 'image/png', '.wasm': 'application/wasm',
};
const args = process.argv.slice(2);
if (args.length < 2) {
  console.error('usage: served_page.mjs <folder> <page> [--slow-fonts MS] [what html_render_check.mjs takes…]');
  process.exit(64);
}
const root = resolve(args.shift()), page = args.shift();
let slow = 0;
const at = args.indexOf('--slow-fonts');
if (at >= 0) slow = Number(args.splice(at, 2)[1]);

const server = createServer((asked, answer) => {
  const path = resolve(root, '.' + decodeURIComponent(asked.url.split('?')[0]));
  let bytes = null;
  if (path.startsWith(root + sep)) try { bytes = readFileSync(path); } catch { /* 404 below */ }
  const kind = extname(path);
  const send = () => {
    answer.writeHead(bytes ? 200 : 404, {'Content-Type': TYPES[kind] ?? 'application/octet-stream', 'Cache-Control': 'no-store'});
    answer.end(bytes ?? '');
  };
  if (slow > 0 && (kind === '.ttf' || kind === '.woff2')) setTimeout(send, slow); else send();
});

const listening = (s) => new Promise((done) => s.listen(0, '127.0.0.1', () => done(s.address().port)));

async function look(port) {
  const other = createServer(), chrome = await listening(other);
  await new Promise((done) => other.close(done));
  const check = resolve(dirname(fileURLToPath(import.meta.url)), 'html_render_check.mjs');
  const p = spawn(process.execPath, [check, `http://127.0.0.1:${port}/${page}`, '--port', String(chrome), ...args], {stdio: ['ignore', 'pipe', 'pipe']});
  let said = '';
  p.stdout.on('data', (b) => { said += b; });
  p.stderr.on('data', (b) => { said += b; });
  return new Promise((done) => p.on('close', (code) => done({code, said})));
}

const port = await listening(server);
let seen;
for (let k = 0; k < 3; k += 1) {
  seen = await look(port);
  if (seen.code !== 2) break;
}
if (seen.code === 0) console.log('ok'); else console.error(seen.said.trim());
server.closeAllConnections();
server.close();
process.exitCode = seen.code ?? 1;
