<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Windows support — verified state, standing rules, and open gaps

> **Running an interactive Windows validation session?**
> See [WINDOWS_SESSION.md](WINDOWS_SESSION.md) for the session checklist and pre-flight steps, and [WINDOWS-history.md](WINDOWS-history.md) for closed gaps and probe logs.

## Compatibility state

The CI matrix runs the full test suite on `windows-latest` (`.github/workflows/ci.yml`) **daily (03:00 UTC schedule) and on every push to `main`**, rather than on every PR: the full Windows leg takes ~30 minutes and rarely diverges independently of the per-PR Linux leg. On a PR, the required `Test (windows-latest)` context is a placeholder that always passes; a red scheduled run gets an agent the same day ([CI_BUDGET.md § The rule that decides placement](CI_BUDGET.md#the-rule-that-decides-placement)).

`make windows-parity` (`scripts/windows_parity.py`) measures every platform gate across `src/`, `tests/`, `scripts/`, and `.github/workflows/`, requiring every gate in `src/` and `tests/` to carry an approved exemption and substitute (`@PLN184`).

| Surface | Windows state |
|---|---|
| **`--interpret`** | Verified across the test suite on `windows-latest` |
| **`--native`** (including `[c] shim` libraries) | C source and shims compile via the host C compiler (§ The C compiler on a Windows runner) and link into one executable |
| **Server networking** (`server` bind/accept) | Verified across `multiplayer_v{2,3,5}.rs` |
| **`parallel { … }`** (`--interpret` and `--native`) | Verified across `tests/threading.rs` and worker-stack-snapshot guards |
| **Placed libraries** (`lib_placement`) | Shared-memory worker transport is Unix-only; Windows runs placed libraries in-process |

## Windows VM and local-host prerequisites

- Rust stable with the **`x86_64-pc-windows-msvc`** target and **MSVC build tools** (`link.exe`), plus `cargo-nextest` (and `gh` when dispatching CI probes).
- **Default MSVC linker** — `.cargo/config.toml` applies `-fuse-ld=mold` on Linux only. If both `-gnu` and `-msvc` toolchains are installed locally, invoke `rustup run stable-x86_64-pc-windows-msvc cargo build --release` explicitly.
- A C compiler for `--native`: MSVC `cl` or MSYS2 UCRT `gcc` 16+ (§ The C compiler on a Windows runner).
- **CodeIntegrity / Smart App Control:** On hosts enforcing WDAC or Smart App Control, freshly built unsigned executables (`loft.exe` and `--native` outputs) are blocked at load (`CodeIntegrity` event 3077) until signed with a trusted certificate. GitHub's `windows-latest` runners do not enforce WDAC.

## The C compiler on a Windows runner

The C backend selects `LOFT_CC`, else `CC`, else `cc` on `PATH` (`platform::c_unit_compiler`). On `windows-latest`, bare `cc` resolves to MinGW-Builds `gcc` 15.2 (`C:\mingw64\bin`), whose IPA-modref pass miscompiles reused-record reads at `-O2` and above (caught by `tests/ctor_literal.rs` case 157 under `--ship`). MSYS2 `gcc` 16.2+ and MSVC `cl` compile the same output cleanly.

Every Windows workflow job that compiles C runs `.github/actions/windows-gcc` first, setting `LOFT_CC=C:/msys64/ucrt64/bin/gcc.exe` without adding MSYS2 `bin` to `PATH` (which would shadow Python and runner tools) and refusing `gcc` older than 16; the MSVC sweep leg sets `LOFT_CC=cl`. On a local machine with `gcc` 15.2, pass `-fno-ipa-modref`.

## Standing Windows portability invariants

Each rule below prevents a silent or opaque Windows-only failure in `src/`, `tests/`, or `scripts/`:

- **LSP file URIs (`loft::lsp::path_to_uri` / `uri_to_path`):** Always convert between filesystem paths and `file://` URIs through `src/lsp.rs` — never `format!("file://{}", path.display())` or `strip_prefix("file://")`. Raw Windows backslashes (`file://C:\Users\…`) form invalid JSON escapes (`\U`) and cause `json::parse` to drop LSP messages.
- **Canonicalized paths (`strip_verbatim_disk`):** `fs::canonicalize` on Windows returns extended-length `\\?\D:\…` (`VerbatimDisk`) paths, which never match plain `D:\…` (`Disk`) paths under `Path::starts_with` or string prefix checks. Every canonicalized path entering shared compiler/package path space goes through `strip_verbatim_disk` (`src/main.rs`), matching `abs_file`.
- **Bundle / archive path escape check (`verify_self::manifest_path_escapes`):** Check escapes via a `Path::components()` walk (`Prefix | RootDir | ParentDir`), never `Path::is_absolute()`. On Windows, `Path::new("/etc/x").is_absolute()` is `false` (no drive letter), yet `Path::new("C:\\bundle").join("/etc/x")` still replaces the root to `C:\etc\x`.
- **Atomic DLL + import-library staging:** A PE import library (`--out-implib`) records the DLL basename passed to `-o` at link time (PE ignores `-Wl,--soname`). Building to `<stem>.<pid>.tmp` and renaming leaves `.tmp` baked into the `.lib`, failing at load with `STATUS_DLL_NOT_FOUND` (`0xC0000135`). Build artifacts under their **final basenames inside a per-PID staging directory**, then atomically rename into place (`src/c_shim.rs`, `src/platform.rs`).
- **Process liveness (`pid_alive`):** Query process liveness on Windows with `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetExitCodeProcess` (`259` = `STILL_ACTIVE`). Do not use `WaitForSingleObject` without `SYNCHRONIZE` access — it returns `WAIT_FAILED` (`0xffffffff`) for every openable PID.
- **Process-tree termination (`taskkill /T` before `child.kill()`):** `killpg` is Unix-only, and a bare `child.kill()` on Windows leaves grandchild processes holding bound ports. Run `taskkill /T` while the direct child is still alive so Windows can walk its child links, before calling `child.kill()`.
- **Spawning `bash` from Rust (`platform::bash_program()` / `Program::bash()`):** Never spawn a bare `"bash"` on Windows — `C:\Windows\System32\bash.exe` is the WSL launcher, which exits 1 with UTF-16 stdout when no WSL distribution is installed. `platform::bash_program()` locates Git for Windows' `bash.exe` beside `git.exe`.
- **Explicit UTF-8 in Python scripts:** Always pass `encoding="utf-8"` to `open()` and `Path.read_text()` / `write_text()`. On Windows runners, `locale.getpreferredencoding(False)` defaults to `cp1252` (`utf8_mode: 0`), corrupting non-ASCII characters (`×`, `—`, `§`) in receipts and docs; `LC_ALL=C` on Linux does not reproduce this.
- **Guards for Windows-only defects:** A portable assertion that already passes on Unix before a fix is vacuous on Linux/macOS; pair `#[cfg(windows)]` assertions with validation via `.github/workflows/windows-probe.yml` (`gh workflow run windows-probe.yml --ref <branch> -f tests="--test <binary>"`).

## Known gaps

### Engine-host live-reload handover on Windows

The serve path, WebSocket upgrade, world-state event loop, UDP-beside-TCP binding on one port, and ~72 µs sequential close-then-rebind all pass on `windows-latest` (`tests/windows_probe.rs`). Because Windows does not offer Unix `SO_REUSEPORT` listener overlap (a second bind on a held port returns `AddrInUse`), live-reload port handover requires a two-phase sequence:
1. New build restores world state and signals *restored* before binding.
2. Old build closes its listener and signals *go*; new build binds (~72 µs) and serves (on child death after *go*, the old build rebinds and resumes).

**Still unprobed / open:**
- End-to-end flip/reload/rebuild lifecycle test on Windows.
- Swap rollback grandchild cleanup in `src/engine_host.rs`: rollback currently terminates the handover target with bare `child.kill()`, which can orphan a grandchild placed in its own process group on both Unix and Windows.

## Falsifier: the emulated Windows host

**`LOFT_POISON_HOST=windows`** (runtime, both backends, Linux and macOS) runs a loft program's file handling under Windows path and naming rules so platform assumptions fail locally without a Windows machine. On Windows itself the switch is a no-op.

Every path a program observes uses Windows spelling on drive `L:` (`temp_dir()` returns `L:/tmp`, directory listings return `L:/…`), and `file_access` (`src/file_access/emulated.rs`) enforces Windows naming rules over the host filesystem:
- reserved characters and DOS device names are refused;
- trailing dots and spaces are stripped;
- `name:stream` routes to an alternate data stream;
- entry lookup matches case-insensitively.

**Scope:** Covers program file operations resolved through `Stores::resolve_path` and `file_access::given`. Compiler-internal paths use host rules; store persistence is verified by the daily `windows-latest` suite.

**Checks:**
- unit tests in `src/file_access/emulated.rs` (`file_access::with_program_host`);
- `tests/scripts/a-program-cannot-tell-which-platform-it-runs-on.loft` under `LOFT_POISON_HOST=windows`.

## A compiled program tried without a Windows machine

`loft --native-emit p.c p.loft`, then `zig cc -target x86_64-windows-gnu -w -o p.exe p.c` and `wine p.exe` runs
one program's C against the Windows API on a Linux box: enough for what the runtime asks of the host (arguments,
environment, paths, files).  It is a check while working, not a verdict: the runner's compiler and file system are
the ones that count.

## See also

- [WINDOWS_SESSION.md](WINDOWS_SESSION.md) — interactive Windows session checklist.
- [WINDOWS-history.md](WINDOWS-history.md) — closed Windows gaps, CI run receipts, and retired rustc-writer notes.
- `.github/workflows/ci.yml` and `.github/workflows/windows-probe.yml` — scheduled Windows CI and on-demand probe workflow.
