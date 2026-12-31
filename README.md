
# loft — a language that reads like Python, ships like a distribution

[![CI](https://github.com/loft-lang/loft/actions/workflows/ci.yml/badge.svg)](https://github.com/loft-lang/loft/actions/workflows/ci.yml)
[![License: LGPL-3.0](https://img.shields.io/badge/License-LGPL_v3-blue.svg)](LICENSE)
[![Version](https://img.shields.io/github/v/release/loft-lang/loft?label=version&color=blue)](https://github.com/loft-lang/loft/releases)
[![Libraries](https://img.shields.io/badge/registry-60_libraries-brightgreen)](https://loft-lang.org/loft/)
[![Gallery](https://img.shields.io/badge/gallery-live-brightgreen)](https://loft-lang.org/loft/gallery.html)

[**▶ Try it in the browser**](https://loft-lang.org/loft/playground.html) · [**📘 Docs**](https://loft-lang.org/loft/) · [**🎮 Play Brick Buster**](https://loft-lang.org/loft/brick-buster.html) · [**🖼 Gallery**](https://loft-lang.org/loft/gallery.html) · [**✍ Blog**](https://loft-lang.org/blog/)

---

**loft is a statically typed language with almost no type annotations.** The same source
compiles to a native binary through C, to WebAssembly for the browser, or runs on a
tree-walking interpreter for instant startup. It ships as a **distribution**: the compiler,
a standard library, and **61 libraries** in a registry — graphics and 3D, an HTTP server and
client, cryptography, text engines, geometry — each one itself written in loft, so they read,
debug and ship like your own code.

```loft
struct Point { x: float, y: float }

fn distance(a: Point, b: Point) -> float {
    dx = a.x - b.x;
    dy = a.y - b.y;
    sqrt(dx * dx + dy * dy) ?? 0.0
}

fn main() {
    p1 = Point { x: 0.0, y: 0.0 };
    p2 = Point { x: 3.0, y: 4.0 };
    println("distance: {distance(p1, p2)}")
}
```

```
$ loft hello.loft
distance: 5
```

`vector<T>`, `sorted<T>`, `index<T>` and `hash<T>` collections; bounded generics and
interfaces; `par(...)` for parallel loops; `yield` for generators; `match` for pattern
matching; `?? default` for null safety; format strings like Rust's. Types are inferred, and
mistakes are caught at compile time.

## Getting started

### Download a binary — no toolchain, no compiler

Every download is a **self-contained bundle**: the `loft` binary, the standard library it
loads at runtime, the examples, the reference PDF, and a `SHA256SUMS` of every file. Unzip
it and run it; nothing else is required.

| | what it is | where |
|---|---|---|
| **Stable** | the monthly release, through the full release checklist | [Releases](https://github.com/loft-lang/loft/releases) — pick the `.zip` for your platform |
| **Daily build** | the code of `main` after the first merge of a day; it has not been through the release checklist | [Linux](https://github.com/loft-lang/loft/releases/download/daily/loft-x86_64-unknown-linux-gnu.zip) · [Windows](https://github.com/loft-lang/loft/releases/download/daily/loft-x86_64-pc-windows-msvc.zip) · [macOS (Apple Silicon)](https://github.com/loft-lang/loft/releases/download/daily/loft-aarch64-apple-darwin.zip) |

The Windows and Linux builds are for x86_64 processors.  The Linux build runs on any Linux
with glibc 2.28 or newer: RHEL 8, Debian 10, Ubuntu 20.04 and later; on a musl system such
as Alpine, build from source.  On an Intel Mac, build from source too: 2026.11.0 is the last
release with an Intel Mac bundle, because a release ships only what CI has run and GitHub has no lasting Intel
macOS runner.

These links stay the same and give the newest daily build, so for Linux it is always:

```sh
curl -fLO https://github.com/loft-lang/loft/releases/download/daily/loft-x86_64-unknown-linux-gnu.zip
unzip loft-*.zip && cd loft-*/                        # then run it in place:
bin/loft --interpret examples/hello.loft              # bin\loft.exe on Windows
```

On Linux and macOS a script installs it into `~/.local` and checks the download; without
`--daily` it installs the latest release:

```sh
curl -fsSL https://raw.githubusercontent.com/loft-lang/loft/main/scripts/install.sh | sh -s -- --daily
```

**Without a C compiler, a downloaded bundle runs your program on the interpreter.** loft's
default mode compiles through C with the C compiler already on your machine, and interprets
when there is none — that is normal, not a fault to fix. `--interpret` asks for the
interpreter directly and needs nothing but the bundle. `--native` asks for the C build and
needs no Rust — the C runtime is inside the binary (on
Debian/Ubuntu `build-essential`; for `--native-wasm` add `clang lld wasi-libc
libclang-rt-dev-wasm32`, and `binaryen` for `--html`; macOS and Windows lists are on the
[install page](doc/install.html#native-c)). Keep `bin/` and `default/` together:
the binary loads the standard library from `<binary-dir>/../default`.

*Which code is this?* The file `loft-<system>.txt` beside each daily build names the version, the
commit and the build time: [all files of the daily build](https://github.com/loft-lang/loft/releases/tag/daily).
Each daily build also stays available under its own version, with files that never change: as
`daily-VERSION` on the [releases page](https://github.com/loft-lang/loft/releases), and through
`install.sh --version VERSION`, where `VERSION` is what `loft --version` says.

An installed loft replaces itself.  A release moves to the newest release, and a daily build to the newest daily
build, or to a release that is newer than all of them.  With a version it takes exactly that one, also an older one,
and from a release to a daily build or back; `--dry-run` shows what it would do:

```sh
loft self-update                     # the latest of the kind that runs
loft self-update 2026.11.0           # exactly this release
loft self-update 2026.12.20261230    # exactly this daily build
```

For anything you depend on, use a release.

A pull request is built too. Its builds are files of its run, so they need the
[`gh` CLI](https://cli.github.com) and a GitHub login, and they are kept for 30 days:

```sh
id=$(gh run list -R loft-lang/loft --workflow daily-build.yml --branch BRANCH \
       --limit 1 --json databaseId --jq '.[0].databaseId')
gh run download -R loft-lang/loft "$id" -n loft-daily-x86_64-unknown-linux-gnu
```

### Or build it yourself

```sh
# requires a Rust toolchain (1.96 or later)
git clone https://github.com/loft-lang/loft
cd loft
cargo build --release          # binary at target/release/loft
./target/release/loft examples/hello.loft
```

`make install-user` installs to `~/.local/bin` and `~/.local/share/loft` without root, and
tells you if `~/.local/bin` is not on your `PATH`. `make install` (system-wide
`/usr/local`) elevates only when the prefix is not writable. These are the way onto your
`PATH`; a copied binary runs too — it uses `default/` beside a checkout or `share/loft/`
beside an installed `bin/` when one is there, and otherwise the standard library built
into it.

⚠ Building loft optimised hands one `rustc` a large crate (`codegen-units=1`), which can
exhaust memory on a small machine. If a build is killed, use `CARGO_BUILD_JOBS=1` — each
concurrent `rustc` holds its own peak — or take a daily build above and skip compiling
altogether.

Then:

- **[Learn loft in 30 minutes](doc/learn-loft.md)** — a guided tour with runnable code for
  every concept.
- **[`examples/`](examples)** — eight self-contained programs: hello-world, fibonacci,
  fizzbuzz, structs, collections, pattern matching, file I/O.
- **[VS Code extension](editors/vscode)** — highlighting and snippets. The
  [TextMate grammar](syntaxes/loft.tmLanguage.json) works in Sublime Text and anything else
  that reads one.

```sh
loft prog.loft                 # compile to a native binary and run it
loft --interpret prog.loft     # skip the compile, start now
loft --html prog.loft          # one self-contained page you can host
loft repl                      # an interactive session
loft test                      # run a package's tests
loft debug prog.loft:12        # stop at line 12, read and edit the live frame
```

## The distribution

`loft install <name>` pulls a library from the registry into `~/.loft/registry/`. Every one
of them is written in loft — a few add a small C shim for a window, audio, sockets or
cryptography — so they read, debug and ship like your own
code. Each is tested to produce identical results on the interpreter and the native backend,
and is cross-built for WebAssembly unless it needs a device the browser does not have — in
which case it says so, and CI prints the reason.

<!-- BEGIN registry-summary: hand-kept until USER_DOCS.md § The README generates it -->

| area | libraries |
|---|---|
| **graphics & 3D** | `graphics` · `canvas` · `stage` · `screen` · `scene3d` · `imaging` · `mesh3d` · `glb` · `text2d` · `drawing` · `gridmesh` |
| **GPU** | `gpu`, its backends `gpu_gl` · `gpu_vulkan` · `gpu_metal` · `gpu_record`, and `gpu_host` · `gpu_paint` |
| **games & audio** | `input` · `fixstep` · `tween` · `assets` · `tiles` · `tile_world` · `replay` · `game_protocol` · `audio` · `audio_bus` |
| **geometry** | `shapes` · `hex_field` · `hex_shape` · `hex_form` · `hex_body` · `hex_edge` · and eleven more `hex_*` |
| **networking** | `server` (HTTP + WebSocket) · `web` (client) · `ssh` |
| **text** | `regex` · `markdown` · `html` · `zttext` |
| **data & crypto** | `crypto` · `cbor` · `random` · `time` |
| **programs & scripts** | `script` · `arguments` · `iter` · `pluginabi` |

<!-- END registry-summary -->

```sh
loft api --registry            # the whole installable catalogue, with descriptions
loft api graphics              # one library's public API, with its documentation
loft doc graphics              # render that library's docs as HTML
loft install graphics          # …then `use graphics;` in your program
```

Bounded generics and interfaces keep the libraries type-safe without ceremony, and `loft test`
runs any package's suite.

## What it looks like when it runs

<p align="center">
  <a href="https://loft-lang.org/loft/brick-buster.html">
    <img src="doc/images/hero-brick-buster.png" alt="Brick Buster — a complete arcade game written in loft" width="640">
  </a>
</p>

**A complete arcade game** — paddle, ball, coloured bricks, seven powerups, chiptune music,
hand-designed levels, pause, game-over, an animated paddle explosion — running in your
browser. Click, press **Space**, play. No install, no sign-up, no download.

It is one file — [read all 1,911 lines](tools/brick-buster/25-brick-buster.loft). No engine and no
framework — that file *is* the game. Its sprite sheet is art, not code, drawn once by
[a build step](tools/brick-buster/pack_atlas.loft) into a content pack the game reads and the
browser page carries inside itself.

The [**playground**](https://loft-lang.org/loft/playground.html) runs loft in your browser
with nothing installed, and the [**gallery**](https://loft-lang.org/loft/gallery.html) is the
graphics stack rendering live.

## Maturity

loft uses calendar versions (`YYYY.M.N`) and is stabilising toward **contract 1** — the point
at which compatibility becomes absolute and no working program ever breaks again. Until then
the rule is narrower and written down: what a released version promises is kept, and a
breaking change needs a documented reason and a migration
([COMPATIBILITY.md](doc/claude/COMPATIBILITY.md)).

What that means in practice today:

- **The language and the standard library are stable in normal use** — thousands of tests run
  every change on both backends, and the 61 published libraries are recompiled against every
  change that reaches `main`.
- **The libraries version independently** and declare their own compatibility floors.
- **The edges are still moving**: some diagnostics and some newer library APIs.

Open issues are tracked publicly, and every fix records whether it strained the contract or
merely honoured it.

## Documentation

Full reference, tutorial, feature catalogue and a printable PDF at
<https://loft-lang.org/loft/>.

- **[Language reference](https://loft-lang.org/loft/)** — 38 topic pages. On the 35 numbered
  ones every code example is executed as a test on both backends, so what you read is what
  runs; the two comparison pages are hand-written and each claim on them runs as a test
  program, and the performance page is hand-written and checked by hand.
- **[Feature catalogue](https://loft-lang.org/loft/33-features.html)** — 127 entries across
  language features and architecture, 76 with runnable examples.
- **`loft doc <package>`** — render any installed library's guide and API reference as HTML.

Build the site locally with `make wasm` (playground + gallery) then `make doc`,
and open `doc/index.html`.

## How loft is built — and why it cannot be orphaned

loft is developed almost entirely by AI coding agents, steered by one person who put
**documentation and tooling above writing code**. So everything needed to work on loft is in
this public repository: the full source, over 350,000 lines of documentation, and thirteen
**executable skills** that teach an agent *how* to fix a bug, change code generation, or ship
a library. Point any capable coding agent at the repo, let it load the skills, and it can
continue the work — investigate, fix, verify on both backends, and land through `make ci`.
The project's knowledge lives in the repository, not in a founder, so its **bus factor is
effectively zero**:
[How loft develops itself, and how to prove it yourself](doc/claude/BUS_FACTOR.md).

## Contributing

Highest-impact areas today:

- **Library guides** — most of the 61 libraries have a solid API and no introduction. One
  runnable getting-started page is the highest-value thing you can write
  ([USER_DOCS.md](doc/claude/USER_DOCS.md)).
- **Example programs** — small playable games and demos that show the language off.
- **Libraries** — publish a package; each is plain loft, so the bar is low
  ([LIBRARY_AUTHORING.md](doc/claude/LIBRARY_AUTHORING.md)).
- **WebGL backend** — closing the last gaps between native and browser rendering.

[DEVELOPMENT.md](doc/claude/DEVELOPMENT.md) has the workflow; [ROADMAP.md](doc/claude/ROADMAP.md)
lists the work ahead.

## License

LGPL-3.0-or-later — see [LICENSE](LICENSE).
