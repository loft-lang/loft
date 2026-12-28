#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# loft#3191 — headless gate: a page that waits for a fetch goes on when it has answered, not at the next
# frame.  A store is loaded by its URL from a server that takes its time, between frames the program
# yields, and one that is not there still answers false.  The browser runs without WebGL, as on a
# machine with no graphics: a program that opens no window yields its frames there too, and one that
# asks for a window is told no.
#
# Requires: a built loft, python3, a headless-capable chromium.  Exits 0 on pass, 1 on fail.
set -u
case "${1:-}" in --help) sed -n "5,11p" "$0"; exit 0 ;; esac
cd "$(dirname "$0")/../.."
LOFT="${LOFT:-$PWD/target/release/loft}"
WORK="$(mktemp -d)"
CHROME="$(command -v chromium || command -v chromium-browser || command -v google-chrome || echo chromium)"
trap 'rm -rf "$WORK"' EXIT
if [ ! -x "$LOFT" ]; then echo "SKIP: no $LOFT — run 'cargo build --release' first"; exit 0; fi
if ! command -v "$CHROME" >/dev/null 2>&1; then echo "SKIP: no headless chromium"; exit 0; fi
if ! command -v python3 >/dev/null 2>&1; then echo "SKIP: no python3"; exit 0; fi

# Every answer comes several frames late; the port is the system's to choose.
cat > "$WORK/serve.py" <<'PY'
import functools, http.server, sys, time
class Slow(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if ".store" in self.path:
            time.sleep(0.3)
        super().do_GET()
    def log_message(self, *a):
        pass
s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Slow, directory=sys.argv[1]))
print(s.server_port, flush=True)
s.serve_forever()
PY
python3 "$WORK/serve.py" "$WORK" > "$WORK/port" 2>/dev/null &
SRV=$!
trap 'kill $SRV 2>/dev/null; rm -rf "$WORK"' EXIT
for _ in $(seq 50); do [ -s "$WORK/port" ] && break; sleep 0.1; done
PORT="$(cat "$WORK/port")"
[ -n "$PORT" ] || { echo "FAIL: the server did not start"; exit 1; }

TYPES='struct Row { a: integer, b: text }
struct Db { rows: vector<Row> }'
cat > "$WORK/make.loft" <<LOFT
$TYPES
fn main() {
  d = Db { rows: [Row { a: 1, b: "one" }, Row { a: 2, b: "two" }] };
  println("{store_persist_copy(d, "db.store")}");
}
LOFT
cat > "$WORK/fetch.loft" <<LOFT
$TYPES
fn frame();
#native "loft_gl_swap_buffers"
fn window(width: integer, height: integer, title: text) -> boolean;
#native "loft_gl_create_window"

fn main() {
  for i in 0..2 {
    d: Db = Db { rows: [] };
    ok = store_load_url_trusted(d, "http://127.0.0.1:$PORT/db.store");
    println("load {i}: {ok} {len(d.rows)} {d.rows[1]?.b}");
    frame();
    frame();
  }
  none: Db = Db { rows: [] };
  println("none: {store_load_url_trusted(none, "http://127.0.0.1:$PORT/none.store")}");
  println("window: {window(8, 8, "w")}");
  println("end");
}
LOFT
(cd "$WORK" && "$LOFT" --interpret make.loft >/dev/null) && [ -s "$WORK/db.store" ] \
  || { echo "FAIL: the store was not written"; exit 1; }
BUILD="$(LOFT_TIMEOUT=$(( 600 * ${WAIT_SCALE:-1} )) "$LOFT" --html "$WORK/fetch.html" "$WORK/fetch.loft" 2>&1)"
[ -s "$WORK/fetch.html" ] || { echo "FAIL: no page written"; echo "$BUILD" | tail -20; exit 1; }

DOM="$(timeout -k 5 $(( 120 * ${WAIT_SCALE:-1} )) "$CHROME" --headless --disable-gpu --disable-3d-apis --no-sandbox \
        --virtual-time-budget=$(( 20000 * ${WAIT_SCALE:-1} )) \
        --dump-dom "http://127.0.0.1:$PORT/fetch.html" 2>/dev/null)"
OUT="$(printf '%s\n' "$DOM" | sed -n '/id="out"/,/<\/pre>/p')"
fail=0
for want in "load 0: true 2 two" "load 1: true 2 two" "none: false" "window: false" "end"; do
  case "$OUT" in *"$want"*) ;; *) echo "FAIL: the page did not say '$want'"; fail=1 ;; esac
done
[ $fail -eq 0 ] && echo "PASS: a page goes on with a fetch when it has answered" || printf '%s\n' "$OUT" | head -20
exit $fail
