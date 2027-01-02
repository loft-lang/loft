# The Tier-2 `[wasm.bridge]` recipe

Read this when a library's `[c] shim` must call the **page** it runs in (`--html`): sockets, the
DOM, a canvas, WebCrypto.  Wasm cannot reach those itself, so the shim declares them as imports
and the library ships the JavaScript that provides them.  A shim that needs only the C library
needs no bridge: it links on every target.  Full reference:
[PACKAGES_TARGETS.md § Wasm bridges](../../../../doc/claude/PACKAGES_TARGETS.md),
[WASM.md](../../../../doc/claude/WASM.md) § Library `[wasm.bridge]` packages,
[HTML_EXPORT.md](../../../../doc/claude/HTML_EXPORT.md).

## The shape (three parts)

```
my_lib/
├── loft.toml            # [c] shim = "c/my_lib.c"  and  [wasm.bridge] host_js = "wasm/host.js"
├── src/my_lib.loft      # the loft API; `#c` binds the shim's functions
├── c/my_lib.c           # the shim; its LOFT_BROWSER arm declares the host functions
└── wasm/host.js         # the JavaScript that provides them
```

1. **The shim's `#if defined(LOFT_BROWSER)` arm** declares each host function as an import of a
   module with the `loft_` prefix
   (`__attribute__((import_module("loft_my_lib"), import_name("f")))`) and calls it.  The other
   arm holds the host-target code.
2. **`wasm/host.js`** pushes a callback `(imports, ctrl, getMem)` onto
   `globalThis.LOFT_WASM_EXTENSIONS`, and the callback sets `imports.loft_my_lib = { f: … }`.
   `loft --html` copies the file into the page.
3. **The bytes** cross as `(ptr, len)` over `getMem().buffer`.  There is no serialized envelope.

A Rust bridge crate (`[wasm.bridge] crate`, `[wasm.bridge.routes]`) is not built.  The worked
example is the `web` library's: `src/c/loft_web_page.h` with `doc/loft-web.js`.

## Asyncify — the suspend trap

A host function that waits (a socket read, a fetch, a frame) needs the module transformed so that
it can unwind and resume.  `loft --html` runs `wasm-opt --asyncify` itself, with a **fixed** list
of the imports that may suspend (`--pass-arg=asyncify-imports@…` in `src/main.rs`; grep it for the
current entries).  So a library with a new suspending import needs its name added to that list in
loft, not a `wasm-opt` run of its own; an import that suspends while off the list corrupts the
stack.

**`yield_frame()` does nothing in a compiled program; it does not suspend.**  Only an import on the list unwinds the
stack, so a suspending call has an import of its own (`loft_web.ws_yield` is the model).  An
"await" that returns at once, or hangs, is almost always this.

## The boundary traps

- **Fetch `getMem().buffer` again after anything that may grow memory.**  Growth detaches the old
  buffer, and a kept view reads nothing.
- **Check the value, not the absence of a crash.**  A wrong size or order often decodes to
  something plausible: send a distinctive payload and assert it comes back equal.
- **The asyncify control block has a layout of its own.**  When the value round-trips but the
  suspend hangs or a pointer goes wild, suspect that block, not the payload.

## The gate for a bridge

The library is done when `--html` answers what `--interpret` answers.  Without a browser, build
the page, extract its wasm and run it in Node:
`LOFT_WASM_HOST_JS=<lib>/wasm/host.js node tools/wasm_repro.mjs prog.wasm` (WASM.md § Headless
verify loop has the commands).  That harness has no resume loop, so it cannot drive a suspending
import; `tools/wasm_ws_repro.mjs` is the model for one that does.  `--native-wasm` is a different
path (WASI, no page): it never sees `host.js`, and a library that claims it passes the parity gate
there too.
