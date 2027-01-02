# The strict rules of the file by file build

These rules have no exceptions beside the ones written here.  Low memory, a file that compiles on
its own, and loft without Rust are out of reach as soon as one of them gives way (owner: "we have to
be stict in some of our internal designs or otherwise our goals here are totally out of reach").
They bind both halves, but for S3, S6 and S7, which are [built in loft only](#built-in-loft-only).  A change that breaks one is not joined.  Where a rule cannot hold for a
program, that program is brought to the owner; the code gets no second road for it.

| # | Rule | The only exceptions | Checked by |
|---|---|---|---|
| S1 | **The dependency tree comes first and is then fixed.**  One quick pass reads the `use` lines of every file, which stand above all definitions, and builds no header and no IR.  Nothing later adds or removes an edge.  Which file a `use` means depends on the file it stands in, its package's manifest and the library directories, never on what was read before, and a name has one copy in a program, or the program is refused (`@FR-F-Lookup`) | a file without any `use` is scanned as text for the libraries that load by themselves; those, and the `[dependencies]` a package's manifest loads, are edges of the same tree | a job that needs a file outside its branch stops and names it; the same sources give the same tree for any number of jobs |
| S2 | **Libraries are verified first and renewed in the order of the tree**, lowest first.  A first build is the case where every header is missing | none | a job that finds a header missing or old stops |
| S3 | **A source is parsed once** for each state of it, over the whole build: no second parse for a sweep, a pass or a user of the file | none | a count per file in the report of the build: never above 1 |
| S4 | **A library gives its users everything they need: its header, and the IR of its generic functions in the mapped image beside it** (S6).  No user opens the source of a library.  What is missing becomes a field of the header; a private function or constant that a generic names is among it, so that the user's file can make the instance | none | the same count: 0 for each file that is not the job's own |
| S5 | **A header holds no IR, and no list of the functions that a function calls** | none | a check of the header's image |
| S6 | **The IR of a function goes when its header and its C are written** | the template of a generic, and a function that a sandbox policy designates: each in a mapped image beside the header, loaded by who needs it | the switch that removes the IR at once, over the whole suite |
| S7 | **What the C holds is decided on the IR, before it is written.**  No pass reads written C again | none | no routine of the C writer takes written C as its input |
| S8 | **A circle of calls is never walked.**  It lies inside one file (S11).  Each function leaves its own facts, the compile of the file adds one flat sum for each circle; in doubt a copy, and a refusal only where no copy gives the right answer | none | the two orders of compiling the files give the same C |
| S9 | **No fallback.**  What cannot be built file by file stops at once with the file, the function and the reason | the whole build, where it is asked for: `LOFT_PER_FILE=0`, `--ship`, `--production` | no road in the driver from a refusal to a whole build |
| S10 | **Loft code is not moved or rewritten to get past the compiler.**  Right code that is refused is a gap of the compiler | none.  A file cut again along its hierarchy (S11) is moved for a reason of its own, and a changed rule of the language changes its programs | reading, at each join |
| S11 | **Files do not `use` each other**, directly or through other files.  So a file is finished before the next one starts | none once the compiler's own files are untangled; until then such a group is told as advice, and nothing new is built for circles between files | the tree: a group of more than one file is an error |
| S12 | **A routine has one compiled version, so the layout of a type is fixed before its library is compiled** ([kept-references.md](kept-references.md)) | none | no road that parses a library again for a program's use of its types |

`--ship` and `--production` build the program whole, so S5 and S6 save them nothing; S1, S3, S7,
S11 and S12 bind them too.

### Built in loft only

S3, S6 and S7 save memory and time and change no answer: a source parsed once, the IR of a function released, the C
never read again.  The Rust leaves, so they are built in loft in loft and not in the Rust (owner).  The proof is the C,
byte for byte the same as the Rust's.  A step that changes an answer, a message or which programs build is still made
in both halves.

**Under S12: a second form of a function never decides an answer** (owner).  The compiler makes specialised
copies of a function (`src/twins.rs`, `@FR-Fact-Twin`).  Those made for speed are fine and stay inside their file
([function-rows.md](function-rows.md) row 13), so a user of a library never needs its body for one.  Those made
for the answer go: an item handed as its index, a walk or a written place that is followed, the body a function
value calls.  Each becomes the one body, which takes a hidden value from its caller (the place of an item in a
list, or none) and tests what is there
([two-names-one-record.md](../239-runtime-lifetime-removal/two-names-one-record.md)).  Only so is the meaning
tested once: each compiled form would need its own tests, and that gets out of hand with larger functions.
Until a form is replaced it may be widened by a cure; no new kind is made.  The inventory lists them.

S11 and S12 change the language.  Each gets its entry in [the decision register](../../DESIGN_DECISIONS.md) with the
step that builds it and its guard; with S11 `(F-Order)` and @C168 lose the `use` cycle they promise today.

What the code does against these rules is open work of @PLN253, and for S3 in the elaborator and S7
row 1a of [the porter's list](../254-rust-out/PORT_WORK.md).  A check in the last column
is built with the step that makes its rule true, and from then on it stands in the nightly run or
in the gate.
