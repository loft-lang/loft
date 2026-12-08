# The first security review of loft — November 2026

**Draft.** Published one week after the release that carries the fixes named here
(POLICY.md). Numbers like sec#8 are issues in this repository; they become links to the
public issues when it is published.

## What this is

A review of loft and its published libraries for the kinds of defect that are exploited in
software today, the fixes that followed, and what is still open. It was asked for as a
general question — whether a small language stack holds up now that finding bugs has become
cheap — and it turned into sixty findings (plus six follow-on findings from the fixes and weekly scans).

It is not an audit by a security firm, and it should not be read as one. The method and its
limits are stated first, because they decide how much weight the rest can carry.

Every finding is written out in four companion documents:
[stores and the runtime](2026-11-stores-and-runtime.md),
[servers, clients and the libraries](2026-11-network-and-libraries.md),
[the package registry](2026-11-registry.md) and
[developer tooling and the environment](2026-11-tooling-and-environment.md).

## How it was done

Four passes over the source, each by an AI review agent reading code and running nothing:

| Pass | Scope |
|---|---|
| Supply chain | fetching, verifying, unpacking and building packages; self-update; the signing scripts |
| Runtime memory safety | the C runtime every compiled program carries, the unsafe code of the Rust runtime, store files, parsers of external data |
| Network and libraries | the server, web and ssh natives, the vendored TLS and crypto, the libraries that decode content |
| Hostile hardware and environment | devices, drivers, clocks, temp files, debug channels, the browser boundary, the handheld |

Each pass was told to report what it had traced end to end separately from what it only
found plausible, and to list what it checked and found sound.

Then each finding that was fixed was first **reproduced**: a program or a file that shows the
defect on the build before the fix. That step matters more than the passes. It turned one
"heap overflow in a parser" into "an ordinary struct with sixty text fields crashes the
compiled build", confirmed most findings, corrected one, and is the reason this document
can give numbers.

Limits, plainly:

- **Most open findings are not reproduced.** They are a reviewer's reading of the code,
  labelled `unverified`. Some will turn out wrong.
- **Vendored code was not read line by line**: BearSSL, Monocypher, lodepng, stb_vorbis,
  miniaudio.
- **Not covered at all**: the language server, parts of the wasm bridge, the Rust
  mapped-store rebuild, the internals of the compiler's own proofs.
- **The reviews disagreed once.** One reported an environment switch that turns TLS
  verification off; it exists only in a stale comment. Two findings were reached by two
  passes independently (the SSH host key, the self-update staging directory), which is the
  only cross-check the method has.

## What was found, in one paragraph

No way for a stranger on the network to take over an ordinary shipped game. One structural
weakness: a saved store is believed after only its outer structure is checked, and the
compiled build bounds no access to it. A set of ways to crash or freeze a loft-built server
with one connection. A package registry whose signature check was waived by default. Debug
tooling that any web page could drive. And a long tail of size arithmetic and input-length
defects in the C runtime, most of which the Rust runtime does not share.

That last point is the pattern of the whole review: **the C backend was written to match the
Rust runtime's behaviour on honest input, and lacks the checks Rust gives for free on
dishonest input.**

## Findings that are fixed

### Stores

**A store's record numbers and lengths were believed** (sec#8). A save is a file people pass
on. With one number changed in a real saved store:

- the compiled build walked 1,000 elements out of a three-element record, or died without a
  message;
- the interpreter read other records' bytes as elements until it left the store;
- a record number pointing at another existing record gave a silently wrong answer on both.

The existing `store_verify` caught four of six such files: it compared a number against the
size of the whole store, not the record it names, and looked at sixteen elements.

The cure is one walk, used wherever the question is asked: every record number must name a
block that starts there, and every length must lie inside its own record. It runs when the
program asks — through `store_verify`, and inside `store_load_untrusted` and the URL loaders
before anything else reads the file. A plain `store_load` does not run it.

That last choice was made on a measurement. On a 30 MB store of a million records with
texts, running the walk at every load took the shipping build from 5.6 ms to 18.4 ms. A
program reading its own files should not pay that; one opening a stranger's file uses the
loader that does.

**A guard for a store file** (sec#9) was built, measured and then made optional. A SHA-256
of the image and its layout file, kept beside them, says whether the file is the one that
was vouched for. Hashing took the same load from 5.6 ms to 107 ms, so no save writes one.
When one is there, `store_load` warns and `store_load_untrusted` refuses. It is deliberately
not a lock: an edited save is a save, and removing the guard loads it.

Three mistakes on the way are worth recording. The guard was first meant to be a line in the
existing layout file, until it turned out every released loft refuses a layout file with a
line it does not know. It was then written by every save, which broke the upgrade tool until
that was taught to keep it in step. And `delete` was made to remove it, which broke a script
that deletes every file of a directory in turn. Each was caught by an existing test.

**The layout reader of the compiled build overran its work stack** (sec#10) for any struct
with more fields of one type than four times the number of types in its layout. Sixty text
fields was enough. This was found as a security defect and is simply a crash in ordinary
use.

**A vector sized from input** (sec#11): `[x; n]` with three billion elements read as a
negative size in the compiled build, which then filled from a record of a few words. Both
backends now stop with the same message.

### Servers and clients

**One request stopped a loft-built server** (sec#4): the request's stated length sized an
allocation, and a failed allocation aborted the process. Bodies above 16 MiB are answered
413.

**One silent connection froze it** (sec#5): the event loop read a request with no timeout on
the thread that serves every client. It now gives a peer half a second to start, five
seconds in all, and five seconds per send.

**The HTTP client carried credentials to wherever it was redirected** (sec#7). Headers now
stay with the server they were given for; a body is not carried to another server, and
`https` is not redirected to `http`.

**The SSH client accepted any host key** (sec#12) and then sent the password. The server's
key is now named, as OpenSSH names it, before anything is sent, and the library has a
connect that keeps the session only for the key the program names. Plain `connect` still
accepts any key, for compatibility; the documentation says when that is not enough.

**JSON, CBOR and regex each let the input decide a depth or a count** (sec#16, sec#13,
sec#14): two million `[` crashed the JSON parser, nine bytes kept the CBOR decoder looping,
and 80,000 characters under `\w+` overflowed the regex matcher's stack. Each now has a
limit. The regex one is a net, not a cure; see the open list.

### Tooling

**Any web page could drive the debugger** (sec#1, sec#2). `loft debug --serve` accepted a
WebSocket from any origin and evaluates code with the developer's file access; the game
debug channel trusted any connection from the same machine, which a browser's are. Both now
check where the request came from.

**`loft install` did not verify the index signature by default** (sec#3), and a signature of
the wrong length was accepted as "unsigned". The public index also read as a valid advisory
feed with no advisories, because both are signed with the same keys.

**Self-update** (sec#6) verified its download in memory and then unpacked a copy from a
shared temporary directory whose name could be predicted.

**An OGG file's stated length** (sec#15) wrapped the buffer size on 32-bit targets.

### The second pass (21 November)

A second pass went through every open finding, easiest to use first. Each was reproduced
where it could be, fixed where no decision was owed, and otherwise written up as a decision
for the owner (the list under "What is not fixed").

*Files and the runtime.*

- **A text read from a file was not checked to be UTF-8** (sec#55). `f#read(n) as text` built
  a text from whatever bytes arrived: the interpreter without the check Rust requires, the
  compiled build by copying them. Such bytes now leave the text empty on both, as
  `text_from_bytes` answers for them. The finding said the compiled build was lossy; it was
  not, it was unchecked too.
- **Three C runtime guards** (sec#54): a directory walk that started one past the end of an
  empty path, a null width that wrapped when a prefix was subtracted, and a buffer doubling
  that never ended once it wrapped on a 32-bit target.
- **A paged store's page table** (sec#41, in part) was cut to the target's sizes on a 32-bit
  build and then indexed with 64-bit page numbers; such a store is now refused when it
  opens.
- **Scratch files and the fallback cache lived in the shared temporary directory** (sec#45,
  sec#49) under names built from the process id, and native binaries were run from there.
  Both now live in a directory that only the user can enter (`loft-<uid>`, mode 0700, used
  only while it is a real directory the user owns), and otherwise in a fresh one made for
  the run.
- **Every web game on one origin shared one save** (sec#52). Saves are now kept per page;
  an older shared save is carried over on first load, so nobody loses one.

*Servers and clients.*

- **Response headers** (sec#42): a CR LF in a content type, or a bare CR inside a header
  line, began a header the program never wrote. A content type is now cut at its first
  control character and such a line is left out.
- **The HTTP client** (sec#43) wrote the URL path and header lines as given; a URL holding a
  space or control character and a header holding a control character are now refused. A
  redirect to the same host with its default port spelled out counted as another server and
  lost the caller's headers.
- **WebSocket masking** (sec#58, in part): the C client drew its masks from a clock-seeded
  generator and the engine host's client from the payload length; every listener read an
  unmasked client frame. Masks now come from the operating system, and the server library,
  the engine host (listener and control channel, in both runtimes) and the debug server
  close a connection that sends an unmasked frame, as RFC 6455 asks.

*The registry path.*

- **`update`, `pin`, `bundle export`, `registry sync` and `compat` waived a missing index
  signature** (sec#34). Each now refuses an unsigned index unless given `--allow-unsigned`,
  as `install` does. Read-only commands (search, info, the listings, audit) still read one.
- **An older signed index or feed replaced a newer cached one** (sec#35, in part): the
  `updated` stamp was parsed and never compared. An older one is now refused.
- **`bundle import`** (sec#37) wrote the bundle's index, signature and feed into the cache
  before checking any of them; they are now verified first and written as pairs, and the
  command takes `--allow-unsigned`.
- **A tarball without its top directory** (sec#38) was unpacked into the cache root, beside
  the index and every other package. It is now refused.
- **A downloaded library was written where it is loaded from before its hash was checked**
  (sec#39); a kill in between left it there. Downloads are now checked in memory and placed
  only when they match.
- **`LOFT_LEGACY_REGISTRY`** (sec#47) switched install to an old flow that checked no hash
  and no signature. The switch and the flow are gone.

*Libraries.*

- **regex** (sec#27): the matcher kept its backtracking on the call stack, so a long input
  still overflowed a thread with a small stack. Its state is now on the heap, with a ceiling;
  a 200,000-character input matches.
- **crypto** (sec#57): `constant_time_equal`, `hmac_sha256_verify`, and Argon2id
  `password_hash` / `password_verify` (checked against OpenSSL's implementation) were added,
  and `x25519_dh` refuses a small-order public key, whose result is all zeros.
- **random** (sec#59): says it is not for keys, tokens or salts. (The stale switch the same
  finding named in `web.loft` had already been removed.)
- **graphics** (sec#32, sec#48): a composite glyph may now enter at most 256 outlines (a
  1.4 KB font kept the old code busy past a minute); X11 input-method text longer than the
  key buffer is looked up again instead of being copied past it.
- **audio** (sec#33): every advisory registered against stb_vorbis had been reviewed, but
  upstream had since bounded a residue's size (an oss-fuzz find: a huge stack allocation) and
  granule positions. The vendored copy is now v1.25, with our one-line guard kept.

*Decided by the owner and then built* (the options are in each issue).

- **A hoisted loop of the rustc writer trusted a vector's length word** (sec#63): in a store
  loaded without the walk, a word claiming 1,000,000 elements made 2,000 reads walk 16 KB past
  an 8 KB image.  The header now carries the record's room, and every raw access is held to
  it; the same room bounds push windows, which could write past the store.  Measured at the
  ship tier: no cost on `mat4_mul` (9.02–9.23 ns with the bound, 9.02–9.49 without).
- **A hash entry displaced by an insert of the same key stayed readable through a reference**
  (sec#62), and its record was never freed: a removal released such an entry through the
  store, a displacement through the table's arena, which declines a record it does not own.
  Both now share one release; 300,000 displacements stay under a store ceiling the old build
  passed.
- **Registry signatures now name their document** (sec#36): a purpose-prefixed `.sig2` is
  published beside the raw `.sig`, verified first by new clients; the raw form is accepted
  only through a transition.
- **`store_load_url` can pin the layout file beside the image** (sec#40), with an optional
  fourth hash; the loader also stopped fetching that file twice.
- **TLS and SSH floors** (sec#58): the C client and the server listener offer only AEAD
  suites; the SSH client refuses RSA host keys under 2048 bits.

### The third pass and design closures (23–29 November)

Every remaining open design and follow-on finding was decided by the owner, built, and merged onto `main`:

- **Null text as an identity, never a content** (sec#61): a single NUL byte (`"a\0b"[1..2]`) is now a one-byte text rather than `null` on both backends; `null` is only the unset handle, and older saved stores holding the `"\0"` sentinel record upgrade on load (`7c6972f869`).
- **Store soundness over `hash` tables, and C hoisted vector bounds** (sec#64, sec#66): the `@FR-S-Sound` walk now validates inline and arena `hash` headers, buckets and free lists (`7c6972f869`), and C held vector headers clamp raw reads, writes and push windows to the record's claimed room just as `VecHeader` did (`bd5d63b1e3`).
- **Library resolution order and per-run debug tokens** (sec#44, sec#46): declared dependencies and `loft.lock` pins now outrank files in the working directory (`@C173`, with `loft develop` for local library work), and every listening debug server or control channel requires a random per-run token printed at startup (`@C172`, `7c6972f869`).
- **Vetting in registry CI and release signing on Android** (sec#50, sec#51): `scripts/vet-lib.sh` refuses untrusted external repos on developer machines and runs on `loft-lang/registry` pull requests where no signing key lives (`d7274c8dfe`); `--native-android --ship` signs only with the release keystore named under `[android]` in `loft.toml` (`9e84211ef8`).
- **Advisory freshness, shipped registry seed and weekly heartbeat** (sec#35): every loft bundle carries a signed registry seed, an install fails closed when no verified advisory feed can be read or when the last verified check is over 30 days old, and `scripts/registry-heartbeat.sh` re-signs the registry weekly (`9e84211ef8`).
- **Authenticated engine-host UDP sync** (sec#56): the WebSocket upgrade issues a 32-byte random session key and seals every state-sync UDP datagram with a keyed MAC and sequence number on both Rust and C kernels (`9e84211ef8`).
- **Paged remote stores** (sec#41): `REMOTE_STORES.md` and `store_load_key` state the server trust model, the first non-loopback `http://` paged read prints a warning, and zero-trust paged stores are tracked as plan `@PLN230` (`9e84211ef8`).
- **Libraries and C edge bounds** (sec#20, sec#26, sec#28, sec#29, sec#30, sec#65): `server` `0.8.0` adds `allow_origins` and request headers on WebSocket connect (`ee2474a250`); `imaging` `0.5.6` checks PNG pixel dimensions before decoding (`1cca065f97`); `crypto` `0.4.5`/`0.5.0` and `regex` `0.6.3`/`0.6.4` pass full byte counts across NUL bytes (`9a9a869c7e`), `crypto` `0.5.1` caps stored Argon2id verification cost to 256 MiB and 10 passes (`56dc055757`), and `crypto` `0.5.2` wires browser/WASI CSPRNG (`bd18dfe`); `read_bytes` checks file size before reading files over 4 GiB (`9e84211ef8`).
- **Dependency advisory & browser WASI scan (29 November)**: `ed25519-dalek` upgraded `2.2.0 → 3.0.0` (`curve25519-dalek 5.1.0`, clearing `RUSTSEC-2026-0620`, whose nightly-only AVX-512 backend was never compiled on loft's stable toolchain), and browser WASI `random_get` chunks `crypto.getRandomValues` in 64 KiB slices.

## What the fixes change for users

Stated here because a hardening change is also a behaviour change:

- `loft install`, `update`, `pin`, `bundle export`, `bundle import`, `registry sync` and `compat` against an unsigned mirror need `--allow-unsigned`; `LOFT_LEGACY_REGISTRY` no longer exists.
- A refresh served an index or advisory feed older than the cached one fails instead of rolling the cache back, and `loft install` stops if no verified advisory feed has been read within 30 days.
- Declared dependencies and `loft.lock` pins outrank `lib/<name>.loft` in the working directory; use `loft develop` when editing a pinned library locally.
- A server refuses bodies over 16 MiB (`413`) and requests slower than five seconds (`408`); WebSocket listeners can restrict browser origins with `allow_origins` (`server` 0.8.0) and close clients sending unmasked frames.
- The HTTP client strips caller headers across cross-origin redirects, refuses cross-origin bodies and `https`-to-`http` redirects, and refuses URLs with spaces or control characters.
- `store_load_untrusted` refuses corrupted `index`, `spatial`, `trie`, `hash` and `reference` layouts with a line naming the bad offset; `store_load_url` takes an optional fourth argument pinning the `.dschema` hash; non-loopback `http://` paged stores print a one-time notice.
- A single NUL byte in a `text` is a one-byte text rather than `null`; `f#read(n) as text` over non-UTF-8 bytes answers an empty text.
- `json_parse` refuses nesting deeper than 512.
- `loft debug --serve` and `LOFT_DEBUG_CONTROL=1` require the per-run token printed at startup as well as a matching loopback origin.
- Native-build scratch and the home-less cache fallback live under a mode-`0700` `loft-<uid>` directory (`LOFT_TMPDIR` still overrides).
- Shipped `--html --ship` exports ignore `?LOFT_*=` URL switches, and `--html` pages store saves per pathname (`loft-fs-delta:<path>`).
- `--native-android --ship` requires a release `[android]` keystore in `loft.toml`.
- `crypto` 0.5.1+ caps `password_verify` to 256 MiB / 10 passes and refuses small-order X25519 keys; `regex` 0.6.4 matches long and NUL-containing inputs on the heap; `imaging` 0.5.6 bounds PNG pixel count before allocation.
- TLS clients and listeners offer only forward-secret AEAD suites, and SSH refuses RSA host keys under 2048 bits (`ssh` 0.1.6 adds `connect_pinned`).

## What is not fixed

Every security defect filed in `sec#1`–`sec#66` has landed on `main`. What remains open is one test gap and two non-defect plans:

- **32-bit paged-store table wrap test** (sec#41, `no-test`): the refusal is on `main` (`30e03354c`), and the plain-`http://` warning has its test (`tests/store_paged_hostile.rs`), while exercising the `size_t` overflow refusal awaits a 32-bit test cell before `sec#41` is published. Zero-trust remote paged stores continue as feature work under `@PLN230`.
- **Closed as not a defect** (sec#23, sec#53): 38 corrupted paged/lazy/mapped store images through every working-set loader ended cleanly on both backends (`sec#23`, guard kept in `e6d995a7af`); the absence of a recursion cap in `-O3` `--ship` builds (`sec#53`) was ruled ordinary robustness work and continues under growable stacks (`@PLN177`).
- **Closed as not ours** (sec#60): Tanmatsu firmware secure boot, badgelink CRC-32 uploads and shared NVS Wi-Fi credentials belong to the Tanmatsu project (`POLICY.md` § What is ours); patches prepared for its maintainers remain in `patches/sec-60/`.

## What was checked and found sound

- **TLS**: certificate chains and host names are always verified, in both the C client and
  the Rust one; there is no switch that turns it off.
- **Package integrity**: a tarball's hash is checked on the bytes in memory before anything
  is unpacked; a correctly sized wrong signature was always a hard failure; a lockfile's
  hash is enforced; path traversal in archives is refused.
- **Ed25519 signature verification (`RUSTSEC-2026-0620` check)**: `curve25519-dalek` 4.1.3's
  buggy AVX-512 IFMA backend was gated on `nightly` `rustc` (never compiled on loft's stable
  toolchain) and `registry_signing` verifies only compiled-in root keys; upgraded to
  `ed25519-dalek` 3.0 / `curve25519-dalek` 5.1 regardless.
- **The Rust runtime's ordinary store access** is bounds-checked on every read and write.
- **Process spawning** uses no shell.
- **Hash tables** are seeded per table.
- **The C runtime on honest input**: vector, text and file operations clamp and check.
- **The SSH packet layer**: strict key exchange, MAC before use, length bounds, window
  accounting.
- **Crypto glue**: key, nonce and tag lengths are enforced; key generation fails closed
  without OS entropy across native and WASI targets.
- **Plugin loading**: a signature is verified over the exact bytes before a module is
  compiled.

## What the review says about the stack

- **Two runtimes, one set of checks.** Most memory-safety findings are the compiled build
  missing something the Rust runtime has. Where a fix was needed in both, it was written
  twice, and only tests keep the two in step. That is a standing cost of having a C backend,
  and it argues for a shared set of hostile inputs that both must refuse.
- **"From the same machine" is not a trust boundary.** A browser is on the same machine, and
  on a shared host another account is too. Every local listener needs both an origin check
  and a per-run secret.
- **A length from outside is a claim.** The server, the decoders and the store reader each
  used one before checking it against what was actually there.
- **Validation that costs something has to be chosen.** The store work went through three
  designs because the first two put a cost on every program to protect a few. The measured
  numbers, not the threat list, settled it.
- **Falsifying every new test against the unpatched code catches bugs in the fixes.** Writing
  the downgrade test for `sec#7` exposed a use-after-free in the first redirect fix, and
  writing the `mkdir_all` edge test for `sec#54` caught an error-code mismatch with the
  interpreter.

## Tests added

Every landed finding except `sec#41`'s 32-bit page-table wrap now has an automated test on
`main` with a falsification receipt showing it fail when its fix is reverted — including the
follow-up tests added after the second pass: `slow_peer_is_told_408` (`tests/server_natives.rs`),
the `https`-to-`http` downgrade check (`tests/web_natives.rs`), the repeated `group=` layout
line and C edge guards under AddressSanitizer (`tests/store_upgrade.rs`, `tests/c_runtime_edges.rs`),
the crafted `2^28 + 1` OGG granule test (`audio/tests/stated_length.loft`), the SSH rekey and
RSA-1024 host-key checks (`tests/ssh_natives.rs`), the X11 `XBufferOverflow` harness under ASan
(`gpu_gl/tests/x11_key_text.c`, `gpu_vulkan/tests/x11_key_text.c`), the private scratch and
home-less cache checks (`tests/p254_cache_poisoning.rs`), and the flat-list legacy install
refusal (`tests/registry_e2e.rs`).
