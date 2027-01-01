// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I57 — Lexer (source to LexItems)

//! Change a text into symbols to use in the parser.
//! It is possible to link to the current position in the lexer (link) and return to it (revert)
//! when the parser has to try a certain path and might dismiss this later.

use crate::diagnostics::{Diagnostics, Fix, FixKind, Level, diagnostic_format};
use crate::fxhash::FxHashSet as HashSet;
use std::cell::Cell;
use std::fmt::{Debug, Display, Formatter};
use std::io::Result as IoResult;
use std::iter::Peekable;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    /// Expect code with spaces, line ends and remarks removed.
    Code,
    // @F36 — string formatting / format specifiers (+ for-expressions)
    /// Expect formatting expressions, when encountering a closing bracket continue with a string.
    Formatting,
}

/// An item parsed by the lexer.
#[derive(Debug, Clone, PartialEq)]
pub enum LexItem {
    /// This routine cannot directly parse negative number, because - is reported as a token.
    /// Second token is if the number started with a 0. Only needed for string formatting.
    Integer(u32, bool),
    Long(u64),
    /// A float literal and whether its spelling began with a `0` — the leading zero
    /// that a `{f:08.2}` format spec means as "pad with zeros", exactly as [`Self::Integer`]
    /// carries it for `{n:08}`.  The parsed `f64` cannot answer it: `08.2` and `8.2` are the
    /// same number.
    Float(f64, bool),
    Single(f32),
    /// An integer literal with the `l` suffix (`123l`): 64-bit even in a file under
    /// the 32-bit regime, where a plain literal is an `i32`.
    Wide(u64),
    /// A decimal literal with the `d` suffix (`2.5d`): a 64-bit `float` even in a
    /// file under the 32-bit regime, where a plain decimal literal is a `single`.
    Double(f64),
    /// Can be both a keyword and one or more position tokens.  Its text is the lexicon's
    /// own ([`LexConfig`]): a token is one of a fixed set, so it names its spelling and
    /// owns nothing.
    Token(&'static str),
    /// A still unknown identifier.
    Identifier(String),
    /// A constant string: was presented as "content" with possibly escaped tokens inside.
    CString(String),
    Character(u32),
    /// The end of the content is reached.
    None,
}

/// What follows a vector literal's closing `]` ([`Lexer::peek_literal_subscript`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LiteralSubscript {
    /// Not subscripted.
    None,
    /// An element: `[…][i]`.
    Index,
    /// A slice: `[…][a..b]`.
    Slice,
    /// Subscripted, of a kind the scan could not read.
    Unknown,
    /// Not subscripted, and compared: `[…] == v`, also from inside parentheses (`([…]) < v`).
    Compared,
    /// The receiver of a method: `[…].map(…)`.
    Receiver,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Position {
    /// The file name where this construct is found — an INTERNED name ([`FileName`]).
    ///
    /// A position is copied per token and per operator, and the name never changes within a
    /// file, so it is held once per distinct name for the life of the process and a position
    /// only carries the reference: copying one is three words, with no allocation and no
    /// reference count.  An `Arc<str>` here made every token's clone and drop an atomic
    /// increment and decrement — measured, two thirds of the lexer's own time on a JSON parse.
    pub file: FileName,
    /// The line where this result was found.
    pub line: u32,
    /// The position on the line where this result was found.
    pub pos: u32,
}

/// The length of `bytes` and their FNV-1a/64 hash: what says a source file still holds what a
/// stored header was written from, in any checkout, where a modification time says nothing.
#[must_use]
pub fn content_stamp(bytes: &[u8]) -> (u64, u64) {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    (bytes.len() as u64, hash)
}

/// [`content_stamp`] of the file at `path` as it is now; `None` when it cannot be read.
#[must_use]
pub fn file_stamp(path: &str) -> Option<(u64, u64)> {
    crate::file_access::read(path)
        .ok()
        .map(|b| content_stamp(&b))
}

/// A source file's name, held once per distinct name for the life of the process
/// ([`intern_file`]).  Copying one copies a reference; comparing two compares the reference
/// first, so two positions in one file compare in one instruction — the property `Arc<str>`'s
/// identity check gave the comparisons that read it, which a plain `&str` loses (every compare
/// scanned two long paths).  Reads as a `str` everywhere one is expected.
#[derive(Clone, Copy)]
pub struct FileName(&'static SourceFile);

/// One distinct file name, and what is asked of it for every definition the file holds.
struct SourceFile {
    name: &'static str,
    /// [`crate::file_access::is_stdlib_source`] of the name.
    stdlib: bool,
}

/// The name of no file.
static NO_FILE: SourceFile = SourceFile {
    name: "",
    stdlib: false,
};

impl Default for FileName {
    fn default() -> Self {
        no_file()
    }
}

impl FileName {
    /// The name, for as long as the process runs.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.0.name
    }

    /// Is this a file of the shipped standard library
    /// ([`crate::file_access::is_stdlib_source`])?
    #[must_use]
    pub fn is_stdlib(self) -> bool {
        self.0.stdlib
    }
}

impl std::ops::Deref for FileName {
    type Target = str;
    fn deref(&self) -> &str {
        self.0.name
    }
}

impl AsRef<str> for FileName {
    fn as_ref(&self) -> &str {
        self.0.name
    }
}

impl AsRef<std::ffi::OsStr> for FileName {
    fn as_ref(&self) -> &std::ffi::OsStr {
        std::ffi::OsStr::new(self.0.name)
    }
}

impl AsRef<std::path::Path> for FileName {
    fn as_ref(&self) -> &std::path::Path {
        std::path::Path::new(self.0.name)
    }
}

impl PartialEq for FileName {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0) || self.0.name == other.0.name
    }
}

impl Eq for FileName {}

impl PartialEq<str> for FileName {
    fn eq(&self, other: &str) -> bool {
        self.0.name == other
    }
}

impl PartialEq<&str> for FileName {
    fn eq(&self, other: &&str) -> bool {
        self.0.name == *other
    }
}

impl std::hash::Hash for FileName {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.name.hash(state);
    }
}

impl std::fmt::Display for FileName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.name)
    }
}

impl std::fmt::Debug for FileName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.0.name, f)
    }
}

impl From<&str> for FileName {
    fn from(name: &str) -> Self {
        intern_file(name)
    }
}

impl From<&String> for FileName {
    fn from(name: &String) -> Self {
        intern_file(name)
    }
}

impl From<String> for FileName {
    fn from(name: String) -> Self {
        intern_file(&name)
    }
}

/// The file name of a position that has none: a synthetic definition, a test fixture, a
/// runtime error raised outside any source.
#[must_use]
pub fn no_file() -> FileName {
    FileName(&NO_FILE)
}

/// The process-wide copy of a file name, made once per distinct name and never freed: the
/// names are few (one per source file, plus the fixed tags a lexer is opened with), and every
/// position naming that file shares it.
#[must_use]
pub fn intern_file(name: &str) -> FileName {
    use std::sync::{Mutex, OnceLock};
    if name.is_empty() {
        return no_file();
    }
    static NAMES: OnceLock<Mutex<std::collections::HashMap<&'static str, FileName>>> =
        OnceLock::new();
    // Room for every name a process meets, so a compile never pays the set's growth: a
    // growth lands on whichever compile crosses a capacity step, and made two identical
    // compiles allocate differently (the front-end pins, loft#1772).
    let names = NAMES.get_or_init(|| Mutex::new(std::collections::HashMap::with_capacity(256)));
    let mut names = names
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&known) = names.get(name) {
        return known;
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    let file = FileName(Box::leak(Box::new(SourceFile {
        name: leaked,
        stdlib: crate::file_access::is_stdlib_source(leaked),
    })));
    names.insert(leaked, file);
    file
}

impl Position {
    fn format(&self, fmt: &mut Formatter<'_>) -> Result<(), std::fmt::Error> {
        fmt.write_str(&format!("{}:{}:{}", self.file, self.line, self.pos))
    }
}

/// `LOFT_TRACE_LEX=1` — narrate the lexer's POSITION bookkeeping to stderr:
/// each recorded identifier position, each `to()` seek, each `revert`, and each
/// memory replay.
///
/// The reporting cursor is a shared, long-lived thing: any warning pass may seek
/// it backwards to point at an earlier site, and `to()` moves only that cursor —
/// the tokenizer keeps counting lines from wherever it was left.  A seek that is
/// not put back therefore corrupts the line of every LATER diagnostic, and the
/// symptom shows up far from the cause, in an unrelated message (#625).
///
/// Run it over both passes and diff them: the pass that records a token at the
/// wrong line names the seek that preceded it.
pub(crate) fn lex_trace(args: std::fmt::Arguments<'_>) {
    if crate::env_once!(std::env::var_os("LOFT_TRACE_LEX").is_some()) {
        eprintln!("[lex] {args}");
    }
}

/// @PLN91 1a — `LOFT_TRACE_TOKENS=<file>` writes every token loft's own lexer scans from
/// source, once per place, as one line `file<TAB>line<TAB>col<TAB>kind payload<TAB>eline:ecol`
/// — the last the scan cursor after the token, what `Lexer::pos` answers while it is peeked,
/// and so the position a definition made then records: the token
/// stream the selfhost lexer is diffed against.  A token replayed after a `revert` is not
/// scanned again, and a place scanned twice (the second parser pass) is written once.  The
/// stream is the one the PARSER saw, so a string's holes are lexed in the modes it set.
fn trace_token(res: &LexResult, hole: bool, end: &Position) {
    use std::fmt::Write as _;
    use std::io::Write;
    type Sink = Option<(
        crate::file_access::File,
        std::collections::HashSet<(String, u32, u32)>,
    )>;
    static SINK: std::sync::Mutex<Sink> = std::sync::Mutex::new(None);
    let Some(path) =
        crate::env_once!(@value Option<String>, std::env::var("LOFT_TRACE_TOKENS").ok())
    else {
        return;
    };
    let Ok(mut sink) = SINK.lock() else {
        return;
    };
    if sink.is_none() {
        let Ok(f) = crate::file_access::create(path.as_str()) else {
            return;
        };
        *sink = Some((f, std::collections::HashSet::new()));
    }
    let Some((f, seen)) = sink.as_mut() else {
        return;
    };
    let p = &res.position;
    if !seen.insert((p.file.to_string(), p.line, p.pos)) {
        return;
    }
    let esc = |t: &str| {
        let mut o = String::new();
        for c in t.chars() {
            match c {
                '\\' => o.push_str("\\\\"),
                c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                    let _ = write!(o, "\\x{:02x}", c as u32);
                }
                c => o.push(c),
            }
        }
        o
    };
    let item = match &res.has {
        LexItem::Integer(v, z) => format!("int {v}{}", if *z { " 0" } else { "" }),
        LexItem::Long(v) => format!("long {v}"),
        LexItem::Float(v, z) => format!("float {:016x}{}", v.to_bits(), if *z { " 0" } else { "" }),
        LexItem::Single(v) => format!("single {:08x}", v.to_bits()),
        LexItem::Wide(v) => format!("wide {v}"),
        LexItem::Double(v) => format!("double {:016x}", v.to_bits()),
        LexItem::Token(t) => format!("tok {}", esc(t)),
        LexItem::Identifier(t) => format!("id {}", esc(t)),
        LexItem::CString(t) => format!("str{} {}", if hole { "+" } else { "" }, esc(t)),
        LexItem::Character(c) => format!("char {c}"),
        LexItem::None => "none".to_string(),
    };
    let _ = writeln!(
        f,
        "{}\t{}\t{}\t{item}\t{}:{}",
        p.file, p.line, p.pos, end.line, end.pos
    );
}

impl Debug for Position {
    fn fmt(&self, fmt: &mut Formatter<'_>) -> Result<(), std::fmt::Error> {
        self.format(fmt)
    }
}

impl Display for Position {
    fn fmt(&self, fmt: &mut Formatter<'_>) -> Result<(), std::fmt::Error> {
        self.format(fmt)
    }
}

/// The lexer can be iterated to gain a string of results.
#[derive(Debug, Clone, PartialEq)]
pub struct LexResult {
    pub has: LexItem,
    pub position: Position,
}

impl LexResult {
    fn new(it: LexItem, position: Position) -> LexResult {
        LexResult { has: it, position }
    }
}

/// A token as the read that scanned it left the lexer — what [`Lexer::revert`] replays.
///
/// The token alone is not the whole of it.  The parser raises a diagnostic at the scan
/// CURSOR and at the end of the source it consumed ([`Lexer::report_pos`]), and asks the
/// string-interpolation state whether a string literal left a `{…}` hole open
/// (`parse_string`); a replay that served only the tokens left all of them where the first
/// read stopped.  So a caret raised while a generic literal was built again pointed past its
/// closing brace, a format string read a second time kept `Formatting` after its closing quote
/// (`Expect token }`), and every interpolation in a re-read literal was refused
/// (`Expect token ]`).
#[derive(Clone)]
struct Recorded {
    res: LexResult,
    /// The scan cursor once the token was read.
    cursor: (u32, u32),
    /// Where the consumed source ended when the token became the one held.
    prev_end: (u32, u32),
    /// The string-interpolation state the read left: a literal that opens a hole leaves
    /// `Formatting`, with the string the closing `}` resumes.  `None` for a QUEUED piece
    /// (the `.` after `5` in `5.tri()`): it was scanned with the token before it, so it
    /// leaves the state as that token and the parser since left it.  Restoring the state of
    /// the moment it was queued undid the parser's switch into code at a format hole that
    /// starts with a number: `"{5.tri()}"` and `"{5..7}"` read the rest of the hole as text.
    scan: Option<ScanState>,
}

/// The scan cursor over the current source line: the line's own text and a byte offset into
/// it.  It answers what a `Peekable` over the line's characters answers — the character at
/// the cursor, and a step past it — with nothing decoded ahead: the line is neither copied
/// nor spread into a `char` per character first.  A compile and a `T.parse` both read every
/// character of their input through here.
#[derive(Default)]
struct LineCursor {
    line: String,
    /// Byte offset of `cur` in `line`; `line.len()` at the end.
    at: usize,
    /// The character at the cursor, `None` at the end of the line.
    cur: Option<char>,
}

impl LineCursor {
    fn new(line: String) -> Self {
        let mut cursor = LineCursor {
            line,
            at: 0,
            cur: None,
        };
        cursor.cur = cursor.decode();
        cursor
    }

    /// The character at byte offset `at`: one byte for ASCII, a UTF-8 decode otherwise.
    #[inline]
    fn decode(&self) -> Option<char> {
        let byte = *self.line.as_bytes().get(self.at)?;
        if byte < 0x80 {
            Some(byte as char)
        } else {
            self.decode_wide()
        }
    }

    /// [`Self::decode`] for a character of more than one byte: kept out of line, so the
    /// step over an ASCII character stays small enough to be inlined at every scan site.
    #[cold]
    #[inline(never)]
    fn decode_wide(&self) -> Option<char> {
        self.line[self.at..].chars().next()
    }

    /// The character at the cursor, without stepping.
    #[inline]
    fn peek(&self) -> Option<&char> {
        self.cur.as_ref()
    }

    /// The characters from the cursor to the end of the line, for a look-ahead that leaves
    /// the cursor where it is.
    fn rest(&self) -> Peekable<std::str::Chars<'_>> {
        self.line[self.at..].chars().peekable()
    }

    /// The text from the cursor up to the first byte a string scan has to decide about —
    /// the closing quote, a backslash, a control character and, where a string
    /// interpolates (`braces`), a brace — with the number of characters in it.  All of it
    /// is literal content, so the scan copies it as one piece.
    #[inline]
    fn plain_run(&self, braces: bool) -> (&str, usize) {
        let bytes = &self.line.as_bytes()[self.at..];
        let mut len = 0;
        let mut continuation = 0;
        for &byte in bytes {
            if byte == b'"'
                || byte == b'\\'
                || byte < 0x20
                || (braces && (byte == b'{' || byte == b'}'))
            {
                break;
            }
            continuation += usize::from(byte & 0xC0 == 0x80);
            len += 1;
        }
        // Every byte the run stops at is ASCII, so it ends between two characters.
        (&self.line[self.at..self.at + len], len - continuation)
    }

    /// The word at the cursor: its letters, digits and underscores, all ASCII.  Empty
    /// where the cursor is on anything else.
    #[inline]
    fn word(&self) -> &str {
        let bytes = &self.line.as_bytes()[self.at..];
        let len = bytes
            .iter()
            .position(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
            .unwrap_or(bytes.len());
        &self.line[self.at..self.at + len]
    }

    /// The decimal digits at the cursor, and the byte that follows them.
    #[inline]
    fn digits(&self) -> (&[u8], Option<u8>) {
        let bytes = &self.line.as_bytes()[self.at..];
        let len = bytes
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(bytes.len());
        (&bytes[..len], bytes.get(len).copied())
    }

    /// Step over `bytes` bytes that were read as a slice; they end between two characters.
    #[inline]
    fn step_over(&mut self, bytes: usize) {
        self.at += bytes;
        self.cur = self.decode();
    }
}

impl Iterator for LineCursor {
    type Item = char;

    #[inline]
    fn next(&mut self) -> Option<char> {
        let c = self.cur?;
        self.at += if c.is_ascii() { 1 } else { c.len_utf8() };
        self.cur = self.decode();
        Some(c)
    }
}

/// A source kept in memory for a parse that reads it more than once, or out of its order
/// ([`Lexer::resume_at`]): its text and, from the first read on, where each line stands, so a
/// read from line `n` costs the lines it reads and not the whole file.
struct Kept {
    text: std::sync::Arc<str>,
    /// Split as `BufRead::lines` splits a file (a `\r\n` ends a line, a last newline adds none);
    /// else at each `\n` alone, as a source given as a string is.
    as_file: bool,
    lines: std::sync::OnceLock<std::sync::Arc<[KeptLine]>>,
}

/// A line of a [`Kept`] source: its bytes in the text, and the offset the lexer counts for it,
/// one byte for every line end before it.
#[derive(Clone, Copy)]
struct KeptLine {
    from: usize,
    till: usize,
    offset: usize,
}

impl Kept {
    fn new(text: &str, as_file: bool) -> Self {
        Kept {
            text: text.into(),
            as_file,
            lines: std::sync::OnceLock::new(),
        }
    }

    fn lines(&self) -> &std::sync::Arc<[KeptLine]> {
        fn placed<'t>(text: &str, split: impl Iterator<Item = &'t str>) -> Vec<KeptLine> {
            let mut offset = 0;
            split
                .map(|l| {
                    let from = l.as_ptr() as usize - text.as_ptr() as usize;
                    let line = KeptLine {
                        from,
                        till: from + l.len(),
                        offset,
                    };
                    offset += l.len() + 1;
                    line
                })
                .collect()
        }
        self.lines.get_or_init(|| {
            let text = &*self.text;
            if self.as_file {
                placed(text, text.lines()).into()
            } else {
                placed(text, text.split('\n')).into()
            }
        })
    }

    /// The lines from the `skip`th on, each copied when it is read.
    fn read_from(&self, skip: usize) -> Box<dyn Iterator<Item = IoResult<String>>> {
        let (text, lines) = (self.text.clone(), self.lines().clone());
        Box::new((skip..lines.len()).map(move |n| Ok(text[lines[n].from..lines[n].till].into())))
    }
}

/// A lexer that can remember a state via a link and then optionally return to that state.
///
/// It defaults to reading all found data into Text elements but has a list of TOKENS and
/// KEYWORDS that are parsed when a line starts with a token.
// The bool fields are independent lexer modes (interpolation, JSON strings, format-expr /
// backtick state), not a state enum — each toggles a distinct behaviour.
#[allow(clippy::struct_excessive_bools)]
pub struct Lexer {
    lines: Box<dyn Iterator<Item = IoResult<String>>>,
    /// In-memory sources by name (`parse_string` registers them): `switch`
    /// serves these before trying the filesystem, so a `use` that halts and
    /// later RESUMES the current file by name works for virtual sources
    /// (REPL snippets, probes, live-reload's "<live-reload>") — names like
    /// `<probe>` are not openable paths on any platform.
    virtual_files: std::collections::HashMap<String, Kept>,
    /// The files a page handed the module (`add_page_files`), read where a host reads its disk.
    page_files: std::collections::HashMap<String, Kept>,
    /// The bytes each file on disk had when this parse first read it (loft#1648).
    ///
    /// A parse reads every source TWICE — pass 1 and pass 2 each `switch` to it — and the
    /// two passes must parse ONE program: the H5 contract compares their definitions and
    /// refuses a divergence.  Read from disk both times, a file that changed in between (a
    /// registry package another process was still extracting, a concurrent `loft install`,
    /// an editor save) was parsed from different bytes, and H5 fired on a program nothing was
    /// wrong with — the flaky "pass-2-only definition" start.  So the first read keeps the
    /// bytes and every later `switch` to that path in the SAME parse answers them.  Cleared by
    /// [`Self::begin_parse`] at the start of each parse, so the next one sees the disk as it
    /// is then.
    parse_snapshot: std::collections::HashMap<String, Kept>,
    iter: LineCursor,
    peek: LexResult,
    /// Byte offset, in the text this lexer reads, of the line the cursor is in and of the
    /// line after it.  Exact where the text is handed over whole ([`Self::from_str_with`]);
    /// a file's lines arrive without their line ends, so there it counts one byte for each.
    line_at: usize,
    next_line_at: usize,
    /// Byte offset of the place the token in `peek` was read at — where its `position`
    /// stands — or `usize::MAX` for a token served from the replay buffer.
    token_at: usize,
    /// The byte length of the token in `peek` as it is written in the source, when it was
    /// written plainly: a number of decimal digits alone, a `"…"` literal (the length is
    /// its content's) with no escape, no control character and no hole.  What such a
    /// token says is its source text, so a reader with a stricter grammar than loft's — the
    /// JSON reader — has nothing to check in the source and knows where the token ends.
    plain: Option<u32>,
    /// Keep the scanned items in memory when a Link is created to return when reverted to this link.
    memory: Vec<Recorded>,
    /// The scan cursor a replay from [`memory`](Self#structfield.memory) left, restored when
    /// the source is scanned again: while a token is replayed, the cursor is the one it had.
    replay_return: Option<(u32, u32)>,
    /// Keep track of the number of currently in use links
    links: Rc<Cell<u32>>,
    /// Keep track of where we are in the current memory structure
    link: usize,
    position: Position,
    /// End of the token BEFORE the current one — where the source the parser has
    /// already consumed stops.  A diagnostic about a construct the parser has finished
    /// belongs here rather than at the scan cursor, which has run on to the next token;
    /// see [`report_pos`](Self::report_pos).
    prev_end: Position,
    /// Where the identifier last consumed starts ([`name_pos`](Self::name_pos)).
    name_pos: Position,
    /// loft#2584 — how many CALL and BLOCK forms the parser has consumed: a `(` straight after a
    /// name, a `)` or a `]`, and every `{`.  Pass 1 compares it before and after a right side
    /// to learn whether that side calls anything, which its IR cannot say: a call to a name
    /// declared later in the file leaves no IR on pass 1.  A replayed token counts again,
    /// which only ever makes a side look effectful.
    pub call_forms: u32,
    /// Was the last consumed token a name, a `)` or a `]` — a place a `(` makes a call?
    after_name: bool,
    /// `@PLN251` H2: while the header sweep reads a function's header, the names and operator
    /// tokens consumed (`Lexer::mention_of`) — the header's half of the function's mention set.
    pub(crate) mentions: Option<std::collections::BTreeSet<String>>,
    /// Where [`to`](Self::to) moved the reporting position away FROM, until the next
    /// token is scanned.
    ///
    /// `to()` moves the reporting line/pos but not the read cursor, so a seek that is
    /// never undone offsets every position derived from the lexer for the rest of the
    /// file — the caret, the `file:line` of a runtime span, the line the compiler
    /// injects into `assert`.  Restoring it at the next freshly scanned token bounds a
    /// missing restore to the one diagnostic it was made for.
    seek_return: Option<(u32, u32)>,
    tokens: HashSet<&'static str>,
    /// [`token_tables`] of `tokens`: the token an ASCII character is alone, and which
    /// characters begin a two-character token — so a punctuation character costs an index,
    /// not a set lookup, and the two-character lookup runs only where one can match.
    tok1: [Option<&'static str>; 128],
    tok2: [bool; 128],
    keywords: HashSet<&'static str>,
    /// The comment marker (from it to end-of-line is skipped); loft `//`.  See
    /// [`LexConfig`].
    comment: &'static str,
    /// Whether `"…"` literals interpret `{…}` as interpolation (loft) or as literal
    /// braces (configs).  See [`LexConfig::interpolate_strings`].
    interpolate_strings: bool,
    /// Whether `"…"` literals accept JSON string escapes (`\/`, `\uXXXX` + surrogate
    /// pairs).  See [`LexConfig::json_strings`].
    json_strings: bool,
    /// Whether a number takes the 64-bit literal suffixes `l` / `d`.  See
    /// [`LexConfig::wide_suffixes`].
    wide_suffixes: bool,
    /// @PLN109 — set by [`json_unicode_escape`](Self::json_unicode_escape) when an
    /// unpaired `\uXXXX` high surrogate had to over-read past its 4th hex digit (to
    /// look for a low surrogate that was not there), leaving the char iterator one
    /// position PAST the escape rather than AT its last char.  [`string`](Self::string)
    /// honours it by skipping its shared post-escape advance, so the following byte
    /// (e.g. the closing `"`) is not swallowed.
    json_over_read: bool,
    /// Should we expect code with whitespaces here?
    mode: Mode,
    /// True while the lexer is inside a `{...}` format expression of a string literal.
    /// Allows `"` (and `\"`) to open a nested string literal instead of closing the outer one.
    in_format_expr: bool,
    /// Which string each OPEN format expression belongs to, innermost last —
    /// what `}` must resume. One entry per open hole rather than a flag,
    /// because a hole can be opened from inside a string literal that is itself
    /// inside a hole (`"{"{y}"}"`). A flag can answer "resume which?" at depth
    /// one and can only be wrong deeper, silently: a flag emitted the inner
    /// string's own `{y}` verbatim and the program printed a plausible wrong
    /// value.
    open_strings: Vec<StrKind>,
    /// How many leading spaces each OPEN backtick literal drops from its lines,
    /// innermost last — `None` until its first content line settles it.
    ///
    /// A stack rather than a field because a backtick literal can be written inside
    /// another one's interpolation hole, and one entry cannot answer for two literals.
    /// It has to be lexer state at all because a literal with a hole is scanned in
    /// SEGMENTS: [`backtick_string`](Lexer::backtick_string) hands the text before the
    /// hole to the parser and returns, and
    /// [`backtick_string_resume`](Lexer::backtick_string_resume) picks the literal up
    /// again with nothing of its own to remember.
    backtick_strip: Vec<Option<usize>>,
    diagnostics: Diagnostics,
    /// The files whose parse stopped before their end (a syntax error left input the parser
    /// could not read): a type declared below that point was never declared, so its uses above
    /// are the echo of that error, not an undefined type (`typedef::files_stopped_early`).
    stopped_files: std::collections::HashSet<String>,
}

/// What one step of the scan found ([`Lexer::scan_once`]).
enum Scanned {
    /// A token, now in `peek`.
    Token,
    /// The end of the input; `peek` is untouched.
    End,
    /// A comment, skipped; `peek` is untouched.
    Comment,
}

/// The lexer's string-interpolation state as it stood after a token was scanned: what a
/// `"…{` opened, and what the `}` that closes it must resume.
///
/// It is lexer state and not token content, so the replay buffer has to carry it beside the
/// tokens.  A literal the parser reads a SECOND time (after a `revert`) is handed its tokens
/// back from the buffer while these fields still describe wherever the live scan had got to,
/// and the parser reads them to decide whether a string has a hole: every interpolation in
/// a re-read literal was refused (`Expect token ]`).
#[derive(Clone)]
struct ScanState {
    mode: Mode,
    in_format_expr: bool,
    open_strings: Vec<StrKind>,
    backtick_strip: Vec<Option<usize>>,
}

/// The string a `}` returns to when it closes a format expression.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StrKind {
    /// `"…"` at statement level.
    Plain,
    /// `` `…` `` — multi-line, resumed by `backtick_string_resume`. The flag is
    /// true when the literal itself sits inside a format expression, which is
    /// what decides whether closing it returns to code or to that expression.
    Backtick(bool),
    /// A string literal written INSIDE a format expression. The flag is true
    /// when it was opened with `\"`, which is then also what closes it.
    Nested(bool),
}

impl Debug for Lexer {
    fn fmt(&self, fmt: &mut Formatter<'_>) -> Result<(), std::fmt::Error> {
        fmt.write_str(&format!("{:?}", self.position))
    }
}

static TOKENS: &[&str] = &[
    ":", "::", ".", "..", ",", "{", "}", "(", ")", "[", "]", ";", "!", "!=", "+", "+=", "-", "-=",
    "*", "**", "*=", "/", "/=", "%", "%=", "=", "==", "<", "<=", ">", ">=", "&", "&&", "|", "||",
    "->", "=>", "^", "<<", ">>", "$", "//", "#", "?", "??", "@", "~",
    // `@FR-Op-Order` — the three-way comparison, the form of `operator compare` (@PLN236 C9).
    // Three characters: `token_tables` leaves it out, and the scanner extends a `<=` to it.
    "<=>",
];

static KEYWORDS: &[&str] = &[
    "as",
    "if",
    "in",
    "else",
    "for",
    "while",
    "continue",
    "break",
    "return",
    "yield",
    "true",
    "false",
    "null",
    "struct",
    "fn",
    "type",
    "enum",
    "interface",
    "pub",
    "and",
    "or",
    "use",
    "match",
    "sizeof",
    "debug_assert",
    "assert",
    "panic",
    "interface",
    "is",
    "operator",
];

/// The tokens that reach an `operator` form without naming it (`Data::is_operator_form_name`):
/// the arithmetic and comparison symbols and their assignments, `as` for a conversion and `for`
/// for an iterator's `next`.
const MENTION_TOKENS: &[&str] = &[
    "+", "-", "*", "/", "%", "+=", "-=", "*=", "/=", "%=", "<", "<=", ">", ">=", "==", "!=", "<=>",
    "as", "for",
];

/// True when `word` is one of loft's reserved keywords (the `KEYWORDS` table above).
/// Used by the script detector to tell a real loose statement that begins with
/// a keyword (`if x { … }`, `for i in …`, `return x`) from a MALFORMED definition whose
/// keyword was mistyped (`funcion main()`), which must not be treated as a script.
/// loft's reserved keywords — the completion provider offers them alongside
/// in-scope names.
#[must_use]
pub fn keywords() -> &'static [&'static str] {
    KEYWORDS
}

#[must_use]
pub fn is_keyword(word: &str) -> bool {
    KEYWORDS.contains(&word)
}

/// The lexicon a [`Lexer`] tokenises with: its multi-/single-character
/// tokens/operators, its keywords, the comment marker that runs to end-of-line,
/// and whether string literals interpret `{…}` as interpolation.  `Default` is
/// loft's own lexicon; a consumer can supply another so the SAME lexer tokenises a
/// different surface syntax (e.g. [`LexConfig::config`] for `loft.toml`, which uses
/// `#` comments and treats `{ }` in strings as literal) — so there is no second
/// lexer in the codebase.
#[derive(Clone)]
pub struct LexConfig {
    /// Tokens/operators recognised — single- AND multi-character (both are matched
    /// against this set).  MUST contain `comment`.
    pub tokens: HashSet<&'static str>,
    /// Bare identifiers promoted to keywords.
    pub keywords: HashSet<&'static str>,
    /// The comment marker: from it to end-of-line is skipped (loft `//`, TOML `#`).
    pub comment: &'static str,
    /// When true (loft), a lone `{` in a `"…"` literal opens a `{expr}` format slot;
    /// when false (configs), `{` / `}` are literal string content.
    pub interpolate_strings: bool,
    /// When true (@PLN109 JSON mode), `"…"` literals additionally accept JSON's
    /// string escapes — `\/` and `\uXXXX` (four hex, no braces) with surrogate-pair
    /// combining — on top of loft's own escape set (loft is a lenient superset, not
    /// a JSON validator).  Off for all normal loft / config lexing, so loft source
    /// string semantics are unchanged.
    pub json_strings: bool,
    /// When true (loft source), `123l` and `2.5d` are the 64-bit literals the
    /// 32-bit regime needs.  Off for JSON and configs, whose numbers take no suffix: there a
    /// letter after a number stays the next token, so `1.5d` in JSON is refused at the `d`,
    /// as every reader of it (the C runtime's included) refuses it.
    pub wide_suffixes: bool,
}

impl Default for LexConfig {
    /// loft's own lexicon: the `TOKENS` + `KEYWORDS` tables, `//` comments, and
    /// `{…}` string interpolation.
    fn default() -> Self {
        LexConfig {
            tokens: TOKENS.iter().copied().collect(),
            keywords: KEYWORDS.iter().copied().collect(),
            comment: "//",
            interpolate_strings: true,
            json_strings: false,
            wide_suffixes: true,
        }
    }
}

impl LexConfig {
    /// A lexicon for a config surface (e.g. `loft.toml`): the given `tokens` and
    /// `comment` marker, no keywords, and NO string interpolation (`{ }` are
    /// literal).  `comment` is added to `tokens` automatically so it lexes.
    #[must_use]
    pub fn config(tokens: &[&'static str], comment: &'static str) -> Self {
        let mut tokens: HashSet<&'static str> = tokens.iter().copied().collect();
        tokens.insert(comment);
        LexConfig {
            tokens,
            keywords: HashSet::default(),
            comment,
            interpolate_strings: false,
            json_strings: false,
            wide_suffixes: false,
        }
    }

    /// A lexicon for JSON (@PLN109): the structural tokens `{ } [ ] : ,` plus the
    /// number sign `-` (loft's lexer reports `-` as its own token; the JSON parser
    /// combines it with the following number, since a JSON number can be negative).
    /// No keywords (`true`/`false`/`null` lex as identifiers — the JSON parser
    /// dispatches on them), no comment, no `{…}` interpolation, and JSON string
    /// escapes enabled.
    #[must_use]
    pub fn json() -> Self {
        // `.` is a token so a `Dialect::Lenient` qualified enum tag (`Category.Daily`)
        // tokenises as `Ident "." Ident` rather than choking the lexer; the JSON
        // parser raw-scans the full dotted identifier and skips past these tokens.
        // (Fractional numbers like `1.5` are still read as a single number token
        // before the `.` token rule applies.)  `(` and `)` hold a tuple as loft writes one,
        // which only `Dialect::Lenient` reads.
        let tokens: HashSet<&'static str> = ["{", "}", "[", "]", "(", ")", ":", ",", "-", "."]
            .into_iter()
            .collect();
        LexConfig {
            tokens,
            keywords: HashSet::default(),
            comment: "",
            interpolate_strings: false,
            json_strings: true,
            wide_suffixes: false,
        }
    }
}

#[derive(Debug)]
pub struct Link {
    links: Rc<Cell<u32>>,
    pos: usize,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.links.set(self.links.get() - 1);
    }
}

fn hex_parse(val: &str) -> Option<u64> {
    let mut res: u64 = 0;
    for ch in val.chars() {
        if ch.is_ascii_digit() {
            res = res * 16 + ch as u64 - '0' as u64;
        } else if ch.is_ascii_hexdigit() {
            res = res * 16 + 10 + ch.to_ascii_lowercase() as u64 - 'a' as u64;
        } else {
            return None;
        }
    }
    Some(res)
}

fn bin_parse(val: &str) -> Option<u64> {
    let mut res: u64 = 0;
    for ch in val.chars() {
        if ('0'..='1').contains(&ch) {
            res = res * 2 + ch as u64 - '0' as u64;
        } else {
            return None;
        }
    }
    Some(res)
}

fn oct_parse(val: &str) -> Option<u64> {
    let mut res: u64 = 0;
    for ch in val.chars() {
        if ('0'..='7').contains(&ch) {
            res = res * 8 + ch as u64 - '0' as u64;
        } else {
            return None;
        }
    }
    Some(res)
}

impl Default for Lexer {
    fn default() -> Self {
        let cfg = LexConfig::default();
        Lexer {
            virtual_files: std::collections::HashMap::new(),
            page_files: std::collections::HashMap::new(),
            parse_snapshot: std::collections::HashMap::new(),
            call_forms: 0,
            after_name: false,
            mentions: None,
            prev_end: Position {
                file: crate::lexer::no_file(),
                line: 0,
                pos: 0,
            },
            name_pos: Position {
                file: crate::lexer::no_file(),
                line: 0,
                pos: 0,
            },
            lines: Box::new(Vec::new().into_iter()),
            peek: LexResult {
                has: LexItem::None,
                position: Position {
                    file: crate::lexer::no_file(),
                    line: 0,
                    pos: 0,
                },
            },
            position: Position {
                file: crate::lexer::no_file(),
                line: 0,
                pos: 0,
            },
            memory: Vec::new(),
            replay_return: None,
            link: 0,
            links: Rc::new(Cell::new(0)),
            seek_return: None,
            iter: LineCursor::default(),
            line_at: 0,
            next_line_at: 0,
            token_at: 0,
            plain: None,
            tok1: token_tables(&cfg.tokens).0,
            tok2: token_tables(&cfg.tokens).1,
            tokens: cfg.tokens,
            keywords: cfg.keywords,
            comment: cfg.comment,
            interpolate_strings: cfg.interpolate_strings,
            json_strings: cfg.json_strings,
            wide_suffixes: cfg.wide_suffixes,
            json_over_read: false,
            mode: Mode::Code,
            in_format_expr: false,
            open_strings: Vec::new(),
            backtick_strip: Vec::new(),
            diagnostics: Diagnostics::new(),
            stopped_files: std::collections::HashSet::new(),
        }
    }
}

/// The closest existing sibling of `path` — a `.loft` file in the same directory
/// whose name is within the shared edit-distance cap, turning a mistyped path
/// into a suggestion rather than a dead end.
pub fn suggest_sibling_file(path: &str) -> Option<String> {
    let p = crate::file_access::PathText::host(path);
    let want = p.file_name()?;
    // An empty parent renders as `.`, the current directory.
    let dir = p.parent()?;
    let names: Vec<String> = crate::file_access::read_dir(&dir)
        .ok()?
        .iter()
        .filter(|e| !e.last_is_unspellable() && e.extension() == Some("loft"))
        .filter_map(|e| e.file_name().map(String::from))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    crate::diagnostics::suggest_similar_capped(want, &refs).map(String::from)
}

impl Lexer {
    /// Construct a lexer over `lines` using `config` as its lexicon (tokens,
    /// keywords, comment marker, string-interpolation).  Pass
    /// `LexConfig::default()` for loft.
    fn new_with(
        lines: impl Iterator<Item = IoResult<String>> + 'static,
        filename: &str,
        config: LexConfig,
    ) -> Lexer {
        Lexer {
            virtual_files: std::collections::HashMap::new(),
            page_files: std::collections::HashMap::new(),
            parse_snapshot: std::collections::HashMap::new(),
            call_forms: 0,
            after_name: false,
            mentions: None,
            prev_end: Position {
                file: intern_file(filename),
                line: 0,
                pos: 0,
            },
            name_pos: Position {
                file: intern_file(filename),
                line: 0,
                pos: 0,
            },
            lines: Box::new(lines),
            peek: LexResult {
                has: LexItem::None,
                position: Position {
                    file: intern_file(filename),
                    line: 0,
                    pos: 0,
                },
            },
            position: Position {
                file: intern_file(filename),
                line: 0,
                pos: 0,
            },
            memory: Vec::new(),
            replay_return: None,
            link: 0,
            links: Rc::new(Cell::new(0)),
            seek_return: None,
            iter: LineCursor::default(),
            line_at: 0,
            next_line_at: 0,
            token_at: 0,
            plain: None,
            tok1: token_tables(&config.tokens).0,
            tok2: token_tables(&config.tokens).1,
            tokens: config.tokens,
            keywords: config.keywords,
            comment: config.comment,
            interpolate_strings: config.interpolate_strings,
            json_strings: config.json_strings,
            wide_suffixes: config.wide_suffixes,
            json_over_read: false,
            mode: Mode::Code,
            in_format_expr: false,
            open_strings: Vec::new(),
            backtick_strip: Vec::new(),
            diagnostics: Diagnostics::new(),
            stopped_files: std::collections::HashSet::new(),
        }
    }

    /// Point the REPORTING position at `scope` so the next diagnostic carries it.
    ///
    /// The read cursor does not move: this is for a warning pass that walks a finished
    /// body and wants its caret on the declaration it is complaining about.  The seek
    /// lasts until the next token is scanned from the source, which then restores the
    /// real cursor — see [`seek_return`](Self#structfield.seek_return).  A pass that
    /// emits several diagnostics and then keeps parsing should still restore explicitly
    /// (`let p = lexer.at(); … lexer.to(p);`), because a position READ back with
    /// [`at`](Self::at) before the next token still sees the seek.
    pub fn to(&mut self, scope: (u32, u32)) {
        lex_trace(format_args!(
            "to() seek {}:{} -> {}:{}",
            self.position.line, self.position.pos, scope.0, scope.1
        ));
        if self.seek_return.is_none() {
            self.seek_return = Some((self.position.line, self.position.pos));
        }
        self.position.line = scope.0;
        self.position.pos = scope.1;
    }

    /// Undo a [`to`](Self::to) seek NOW, restoring the read cursor's own position and
    /// clearing the pending restore.
    ///
    /// For a pass that seeks around ONE call and then keeps raising diagnostics of its
    /// own.  Seeking BACK with a second `to` does not do this: the pending
    /// `seek_return` survives, and [`report_pos`](Self::report_pos) treats a live seek as
    /// a deliberate choice and stops attributing to the consumed source — so every later
    /// diagnostic in that pass silently reverts to the scan cursor.  Measured: seeking
    /// around the block-tail conversion this way sent `Not all code paths return a value`
    /// back onto the FOLLOWING function.
    pub fn end_seek(&mut self) {
        if let Some((line, pos)) = self.seek_return.take() {
            lex_trace(format_args!(
                "end_seek restore {}:{} -> {line}:{pos}",
                self.position.line, self.position.pos
            ));
            self.position.line = line;
            self.position.pos = pos;
        }
    }

    /// Read the next token into `peek`: from the replay buffer while a look-ahead is being
    /// served again, from the source otherwise.  `false` at the end of the input, with
    /// `peek` as it was.
    fn scan(&mut self) -> bool {
        loop {
            match self.scan_once() {
                Scanned::Token => return true,
                Scanned::End => return false,
                Scanned::Comment => {}
            }
        }
    }

    /// One step of [`Self::scan`]: a token put in `peek`, the end of the input, or a
    /// comment skipped — after which the scan starts over, `peek` still the token before it.
    #[expect(
        clippy::too_many_lines,
        reason = "the lexer's one dispatch on the next character"
    )]
    fn scan_once(&mut self) -> Scanned {
        self.plain = None;
        if self.link < self.memory.len() {
            let n = self.memory[self.link].clone();
            self.link += 1;
            lex_trace(format_args!(
                "replay {:?} @ {}:{} (cursor {}:{} -> {}:{})",
                n.res.has,
                n.res.position.line,
                n.res.position.pos,
                self.position.line,
                self.position.pos,
                n.cursor.0,
                n.cursor.1
            ));
            self.peek = self.replay(n);
            return Scanned::Token;
        }
        // Scanning fresh source after a replay: the cursor the replay moved is the scan's
        // own again — and a seek made during the replay moved a replayed cursor, not it.
        if let Some((line, pos)) = self.replay_return.take() {
            self.seek_return = None;
            self.position.line = line;
            self.position.pos = pos;
        }
        // Scanning fresh source: the read cursor is authoritative again, so a
        // reporting seek that was never undone ends here rather than shifting every
        // later position in the file (loft#625's mechanism, at a second site).
        if let Some((line, pos)) = self.seek_return.take() {
            lex_trace(format_args!(
                "seek_return restore {}:{} -> {line}:{pos}",
                self.position.line, self.position.pos
            ));
            self.position.line = line;
            self.position.pos = pos;
        }
        if self.mode != Mode::Formatting {
            loop {
                if let Some(&c) = self.iter.peek() {
                    // A carriage return is whitespace too: text handed over whole (a JSON
                    // document written on Windows, loft#1908) keeps its `\r\n` line ends,
                    // where a source file's lines arrive without them.
                    if c != ' ' && c != '\t' && c != '\r' {
                        break;
                    }
                    self.next_char();
                } else if let Some(line_result) = self.lines.next() {
                    match line_result {
                        Ok(ln) => {
                            // A `#!` first line is skipped, and still COUNTED: without
                            // the increment every diagnostic in a bare script named the
                            // line above the one the editor shows (@PLN179 finding 007).
                            if self.position.line == 0 && ln.starts_with("#!/") {
                                self.position.line += 1;
                                self.next_line_at += ln.len() + 1;
                                continue;
                            }
                            self.enter_line(ln);
                            self.position.line += 1;
                            self.position.pos = 1;
                        }
                        Err(e) => {
                            self.position.line += 1;
                            self.err(
                                Level::Fatal,
                                &format!(
                                    "Cannot read line {} — is the file valid UTF-8? ({})",
                                    self.position.line, e
                                ),
                            );
                            break;
                        }
                    }
                } else {
                    break;
                }
            }
        }
        let pos = self.token_start();
        if let Some(&c) = self.iter.peek() {
            match c {
                '0'..='9' => self.number(),
                '"' => {
                    self.next_char();
                    if self.in_format_expr {
                        self.string_nested(false, false)
                    } else {
                        // The literal starts after its quote: `pos` stepped once, not
                        // the position read back.
                        self.string(Position {
                            pos: pos.pos + 1,
                            ..pos
                        })
                    }
                }
                '`' => {
                    self.next_char();
                    let nested = self.in_format_expr;
                    // A fresh literal: its dedent is not settled until its first content
                    // line.  `close_backtick` pops it.
                    self.backtick_strip.push(None);
                    self.backtick_string(nested)
                }
                '\'' => {
                    self.next_char();
                    self.char()
                }
                ' ' | '\t' => {
                    self.next_char();
                    self.put(LexItem::Token(" "), pos);
                }
                _ => {
                    // Both candidates are spelled in a stack buffer and looked up: the token
                    // returned is the lexicon's own text, so nothing is allocated.  This runs
                    // per operator character, and the two-character candidate is usually
                    // not a token (@PLN166).
                    let mut spelled = [0u8; 8];
                    let one = c.len_utf8();
                    c.encode_utf8(&mut spelled);
                    let found = if c.is_ascii() {
                        self.tok1[c as usize]
                    } else {
                        let single = std::str::from_utf8(&spelled[..one]).unwrap_or_default();
                        self.tokens.get(single).copied()
                    };
                    if let Some(single) = found {
                        self.next_char();
                        // `@FR-F-Spec-Fill` — a spec's fill and flags are ONE character each,
                        // so `Formatting` mode never pairs two into an operator: `{s:=>5}` is
                        // fill `=` then `>`, not the arm arrow, and `{s:->5}`, `{s:>>5}`,
                        // `{s:<>5}`, `{s:^^5}` likewise.  Paired, the fill or the alignment
                        // was lost with nothing said.  A width is read in `Code`.
                        let may_pair = self.mode != Mode::Formatting
                            && (!c.is_ascii() || self.tok2[c as usize]);
                        let token = if let Some(&d) = self.iter.peek() {
                            // Spelled only where the first character can begin a pair.
                            let double = if may_pair {
                                d.encode_utf8(&mut spelled[one..]);
                                std::str::from_utf8(&spelled[..one + d.len_utf8()])
                                    .ok()
                                    .and_then(|double| self.tokens.get(double).copied())
                            } else {
                                None
                            };
                            if let Some(double) = double {
                                self.next_char();
                                if double == "<=" && self.iter.peek() == Some(&'>') {
                                    self.next_char();
                                    "<=>"
                                } else {
                                    double
                                }
                            } else if self.mode == Mode::Formatting && single == "}" {
                                self.resume_string();
                                return Scanned::Token;
                            } else {
                                single
                            }
                        } else {
                            single
                        };
                        if token == self.comment {
                            // The marker and the rest of its line are not a token.
                            while self.iter.peek().is_some() {
                                self.iter.next();
                            }
                            return Scanned::Comment;
                        }
                        self.put(LexItem::Token(token), pos);
                    } else if c == '\\' && self.in_format_expr {
                        // `\"` inside a format expression opens a nested string literal.
                        self.next_char(); // consume '\'
                        if let Some(&nc) = self.iter.peek() {
                            if nc == '"' {
                                self.next_char(); // consume '"'
                                self.string_nested(true, false);
                            } else {
                                self.err(
                                    Level::Error,
                                    &format!("Escape '\\{nc}' is not allowed inside a {{...}} format expression — \
                                     use {{{{ to get a literal '{{' that won't start an expression"),
                                );
                                self.put_none();
                            }
                        } else {
                            self.err(Level::Error, "Unexpected end of input after '\\'");
                            self.put_none();
                        }
                    } else {
                        // A word is looked up as it stands in the line: a keyword names
                        // the lexicon's own text, and only an identifier is copied out.
                        let run = self.iter.word();
                        let len = run.len();
                        if len == 0 {
                            // An unrecognized character: not a known token, not a
                            // number/string/identifier start (e.g. a stray '\' in
                            // code).  Nothing was consumed, so the offending char is
                            // consumed here — without this the lexer re-reads the same
                            // position forever, hanging the parser instead of reporting a
                            // clean error.
                            self.err(Level::Error, &format!("Unexpected character {c:?}"));
                            self.next_char();
                            self.put_none();
                        } else {
                            let word = self
                                .keywords
                                .get(run)
                                .copied()
                                .ok_or_else(|| String::from(run));
                            self.iter.step_over(len);
                            self.position.pos += len as u32;
                            match word {
                                Ok(keyword) => self.put(LexItem::Token(keyword), pos),
                                Err(ident) => self.put_identifier(ident, pos),
                            }
                        }
                    }
                }
            }
            Scanned::Token
        } else if let Some(line_result) = self.lines.next() {
            match line_result {
                Ok(ln) => {
                    self.enter_line(ln);
                    self.position.line += 1;
                    self.position.pos = 1;
                    self.put(LexItem::None, self.position);
                    Scanned::Token
                }
                Err(e) => {
                    self.position.line += 1;
                    self.err(
                        Level::Fatal,
                        &format!(
                            "Cannot read line {} — is the file valid UTF-8? ({})",
                            self.position.line, e
                        ),
                    );
                    Scanned::End
                }
            }
        } else {
            Scanned::End
        }
    }

    /// Make `line` the line the cursor reads.
    fn enter_line(&mut self, line: String) {
        self.line_at = self.next_line_at;
        self.next_line_at += line.len() + 1;
        self.iter = LineCursor::new(line);
    }

    /// The position a token starts at — the cursor's — noted as a byte offset too
    /// ([`Self::peek_offset`]).
    #[inline]
    fn token_start(&mut self) -> Position {
        self.token_at = self.line_at + self.iter.at;
        self.position
    }

    /// Make `has`, read at `position`, the token [`peek`](Self::peek) answers.  Every scan
    /// ends here: the token is built where it is kept, not handed back through its callers.
    ///
    /// The token before it is released FIRST.  Assigned in one statement, the new token
    /// is built in a temporary, the old one's text freed, and the temporary copied in —
    /// a copy read back before its own writes have settled, which was half of what a
    /// token cost in [`Self::cont`].
    #[inline]
    fn put(&mut self, has: LexItem, position: Position) {
        self.peek.has = LexItem::None;
        self.peek = LexResult { has, position };
        self.trace_peek();
    }

    /// The token just put, to the `LOFT_TRACE_TOKENS` stream — loft's own lexicon only.
    #[inline]
    fn trace_peek(&self) {
        if self.interpolate_strings && !self.json_strings {
            trace_token(&self.peek, self.mode == Mode::Formatting, &self.position);
        }
    }

    /// [`Self::put`] for a literal's text: `text` is moved into the token where it is kept.
    #[inline]
    fn put_string(&mut self, text: String, position: Position) {
        self.peek.has = LexItem::None;
        self.peek = LexResult {
            has: LexItem::CString(text),
            position,
        };
        self.trace_peek();
    }

    /// [`Self::put`] for an identifier's name.
    #[inline]
    fn put_identifier(&mut self, name: String, position: Position) {
        self.peek.has = LexItem::None;
        self.peek = LexResult {
            has: LexItem::Identifier(name),
            position,
        };
        self.trace_peek();
    }

    /// [`Self::put`] for a scan that found no token — after its diagnostic.
    fn put_none(&mut self) {
        self.peek = Lexer::none();
    }

    pub fn pos(&self) -> &Position {
        &self.position
    }

    /// Where the identifier [`Self::has_identifier`] last consumed starts.
    #[must_use]
    pub fn name_pos(&self) -> Position {
        self.name_pos
    }

    /// Where the source consumed so far ends.
    #[must_use]
    pub fn consumed_end(&self) -> Position {
        self.prev_end
    }

    /// The line the last consumed token ended on — a body's closing `}` once it is read.
    #[must_use]
    pub fn prev_end_line(&self) -> u32 {
        self.prev_end.line
    }

    /// The parse of the current file stops here, short of its end.
    pub fn note_stopped(&mut self) {
        self.stopped_files.insert(self.position.file.to_string());
    }

    /// The files whose parse stopped short of their end.
    pub fn stopped_files(&self) -> &std::collections::HashSet<String> {
        &self.stopped_files
    }

    /// Start position of the current lookahead token.  `pos()` returns the
    /// scan cursor (the *end* of the peeked token); a diagnostic that should
    /// point at the token the parser is about to consume needs its start.
    pub fn peek_pos(&self) -> &Position {
        &self.peek.position
    }

    /// Does the lookahead token start exactly where the token before it ended — written
    /// with no space between them?  `@FR-N-Present`'s postfix `e!` is that spelling, so a
    /// `!x` that starts the next expression is never read as one.
    #[must_use]
    pub fn peek_glued(&self) -> bool {
        self.prev_end.file == self.peek.position.file
            && self.prev_end.line == self.peek.position.line
            && self.prev_end.pos == self.peek.position.pos
    }

    /// The source text between two positions of ONE line of the current file, as written —
    /// `None` when they span lines or the text is not at hand.  What a diagnostic or a
    /// generated message quotes of the program.
    #[must_use]
    pub fn text_between(&self, from: &Position, to: &Position) -> Option<String> {
        if from.file != to.file || from.line != to.line || from.pos > to.pos {
            return None;
        }
        let name = from.file.as_str();
        let kept = (self.virtual_files.get(name)).or_else(|| self.parse_snapshot.get(name))?;
        let at = kept.lines().get(from.line.checked_sub(1)? as usize)?;
        let line = &kept.text[at.from..at.till];
        let (a, b) = (
            from.pos.checked_sub(1)? as usize,
            to.pos.checked_sub(1)? as usize,
        );
        line.get(a..b).map(|t| t.trim().to_string())
    }

    pub fn at(&self) -> (u32, u32) {
        (self.position.line, self.position.pos)
    }

    /// Where a diagnostic raised right now should point.
    ///
    /// [`position`](Self#structfield.position) is the scan cursor — the END of the token
    /// the parser is currently holding.  Most diagnostics are about source already
    /// CONSUMED: a write to a `const` parameter, a nullable flowing into a non-null slot,
    /// a capture inside a parallel arm.  Those checks can only run once the construct is
    /// complete, and by then the lexer has moved on to the next token.  While that token
    /// is on the same line both answers agree, which is why the cursor looked right; when
    /// it is on a LATER line the cursor attributes the diagnostic to a line the construct
    /// does not occupy.  Measured: `a = 42` followed by `}` on its own line reported the
    /// const write AT the `}`, and blank lines between them carried the caret further —
    /// three lines from the code it names, with a different statement under it.
    ///
    /// So the report goes to the end of the consumed source whenever the current token
    /// has crossed a line boundary.  A site that really is about the token the parser is
    /// HOLDING — `'struct' definitions must be at file scope`, raised while looking at the
    /// keyword — says so explicitly with [`specific`](Self::specific) or
    /// [`pos_diagnostic`](Self::pos_diagnostic); that is a claim only the site can make,
    /// and it is the same shape as the 48 sites already reaching for
    /// [`peek_pos`](Self::peek_pos).
    ///
    /// A deliberate [`to`](Self::to) seek outranks both: that position was chosen.
    /// [`Self::report_pos`] as a [`Position`]: where a diagnostic raised now would point, kept
    /// for one raised later (`Parser::settle_loop_write`).
    #[must_use]
    pub fn report_position(&self) -> Position {
        let (line, pos) = self.report_pos();
        Position {
            file: self.position.file,
            line,
            pos,
        }
    }

    fn report_pos(&self) -> (u32, u32) {
        if self.seek_return.is_none()
            && self.prev_end.line > 0
            && self.prev_end.file == self.position.file
            && self.peek.position.line > self.prev_end.line
        {
            (self.prev_end.line, self.prev_end.pos)
        } else {
            (self.position.line, self.position.pos)
        }
    }

    #[track_caller]
    pub fn diagnostic(&mut self, level: Level, message: &str) {
        crate::diagnostics::audit_site(std::panic::Location::caller());
        let (line, pos) = self.report_pos();
        self.diagnostics
            .add_at(level, message, self.position.file.as_str(), line, pos);
    }

    /// Attach a machine-readable `suggestion` (a replacement token) to the
    /// diagnostic just emitted — call right after a "did you mean 'X'?" so a
    /// tool (`codeAction`) can apply `X` without parsing the prose.
    pub fn suggest_last(&mut self, suggestion: &str) {
        self.diagnostics.suggest_last(suggestion);
    }

    /// @PLN131 — attach "what to write instead" to the diagnostic just emitted.  Call it
    /// immediately after the `diagnostic!` that raised the problem, so the fix and its
    /// diagnostic stay one unit: a suggestion that has drifted from its diagnostic is
    /// misinformation.
    pub fn fix_last(&mut self, fix: Fix) {
        self.diagnostics.fix_last(fix);
    }

    /// The index of the entry a following [`Self::fix_last`] attaches to — for a fix whose
    /// edit is only spellable once more source has been parsed (loft#1003).
    #[must_use]
    pub fn last_diagnostic_index(&self) -> Option<usize> {
        self.diagnostics.last_index()
    }

    /// Attach the edit to an earlier fix, named by the index
    /// [`Self::last_diagnostic_index`] answered.
    pub fn set_fix_edit(&mut self, entry: usize, fix_at: usize, edit: crate::diagnostics::Edit) {
        self.diagnostics.set_fix_edit(entry, fix_at, edit);
    }

    /// Emit a diagnostic carrying a stable `code` (kebab-case kind slug).
    /// @PLN102 arc-E E1 — the code is the frozen identity; prose is free.
    #[track_caller]
    pub fn diagnostic_coded(&mut self, level: Level, code: &'static str, message: &str) {
        crate::diagnostics::audit_site(std::panic::Location::caller());
        let (line, pos) = self.report_pos();
        self.diagnostics.add_at_coded(
            level,
            Some(code),
            message,
            self.position.file.as_str(),
            line,
            pos,
        );
    }

    #[track_caller]
    pub fn specific(&mut self, result: &LexResult, level: Level, message: &str) {
        crate::diagnostics::audit_site(std::panic::Location::caller());
        self.diagnostics.add_at(
            level,
            message,
            self.position.file.as_str(),
            result.position.line,
            result.position.pos,
        );
    }

    #[track_caller]
    pub fn pos_diagnostic(&mut self, level: Level, pos: &Position, message: &str) {
        crate::diagnostics::audit_site(std::panic::Location::caller());
        self.diagnostics
            .add_at(level, message, pos.file.as_str(), pos.line, pos.pos);
    }

    /// Like [`pos_diagnostic`], but carrying a stable `code` — the explicit-position twin of
    /// [`diagnostic_coded`](Lexer::diagnostic_coded).
    #[track_caller]
    pub fn pos_diagnostic_coded(
        &mut self,
        level: Level,
        pos: &Position,
        code: &'static str,
        message: &str,
    ) {
        crate::diagnostics::audit_site(std::panic::Location::caller());
        self.diagnostics.add_at_coded(
            level,
            Some(code),
            message,
            pos.file.as_str(),
            pos.line,
            pos.pos,
        );
    }

    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diagnostics
    }

    /// See [`Diagnostics::rewind`].
    pub fn rewind_diagnostics(&mut self, mark: (usize, Level)) {
        self.diagnostics.rewind(mark);
    }

    /// See [`Diagnostics::rewind_to_reread`].
    pub fn rewind_diagnostics_to_reread(&mut self, mark: (usize, Level)) {
        self.diagnostics.rewind_to_reread(mark);
    }

    /// See [`Diagnostics::drop_repeats_since`].
    pub fn drop_repeated_diagnostics(&mut self, mark: (usize, Level)) {
        self.diagnostics.drop_repeats_since(mark);
    }

    /// `@PLN251` O4 — see [`Diagnostics::set_walk_key`].
    pub fn set_walk_key(&mut self, key: (u32, u32)) {
        self.diagnostics.set_walk_key(key);
    }

    /// `@PLN251` O4 — see [`Diagnostics::order_by_walk`].
    pub fn order_diagnostics_by_walk(&mut self) {
        self.diagnostics.order_by_walk();
    }

    /// Tell this lexer's diagnostics who the compilation's lints are addressed
    /// to.  See [`Diagnostics::reaches_author`].
    pub fn set_lint_scope_for(&mut self, entry: &str) {
        self.diagnostics.set_lint_scope_for(entry);
    }

    pub fn mode(&self) -> Mode {
        self.mode.clone()
    }

    /// Resume the string whose `{` opened the format expression a `}` just
    /// closed. One home for that decision: it is asked from two places, and
    /// answering it differently in either is how a nested string stopped being
    /// resumed at all.
    ///
    /// An empty stack means the `}` closed a hole nothing recorded — a plain
    /// string is the pre-existing behaviour and the safe answer.
    fn resume_string(&mut self) {
        self.plain = None;
        self.in_format_expr = false;
        match self.open_strings.pop() {
            Some(StrKind::Backtick(nested)) => self.backtick_string_resume(nested),
            Some(StrKind::Nested(escaped_delim)) => self.string_nested(escaped_delim, true),
            _ => self.string(self.position),
        }
    }

    /// Does the string literal just returned as a `CString` have a `{…}` of its
    /// own still open?
    ///
    /// `mode` cannot answer this. The lexer runs one token ahead, so a nested
    /// literal is scanned — and its hole opened — BEFORE the enclosing
    /// `parse_string` starts; that loop then sets `Mode::Code` to read its own
    /// expression, and by the time the parser reaches the nested literal the
    /// mode records where the LEXER is, not what this string is. Reading it
    /// anyway is what made `"{"{y}"}"` come out as `{y}`.
    #[must_use]
    pub fn nested_hole_open(&self) -> bool {
        matches!(
            self.open_strings.last(),
            Some(StrKind::Nested(_) | StrKind::Backtick(true))
        )
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if mode == Mode::Formatting && self.peek_token("}") {
            self.mode = mode;
            // The `}` closing a hole is exchanged for the rest of the string.  A replay
            // serves the rest the first read resumed — the source it was scanned from is
            // behind the cursor now — and a read being recorded keeps it for one.
            if self.link < self.memory.len()
                && matches!(self.memory[self.link].res.has, LexItem::CString(_))
            {
                let n = self.memory[self.link].clone();
                self.link += 1;
                self.peek = self.replay(n);
            } else {
                self.resume_string();
                if self.link == self.memory.len() && self.count_links() > 0 {
                    let rest = self.recorded(&self.peek);
                    self.memory.push(rest);
                    self.link += 1;
                }
            }
        } else {
            self.mode = mode;
        }
    }

    /// The token just read, as [`Recorded`] keeps it.
    fn recorded(&self, res: &LexResult) -> Recorded {
        Recorded {
            res: res.clone(),
            cursor: (self.position.line, self.position.pos),
            prev_end: (self.prev_end.line, self.prev_end.pos),
            scan: Some(self.scan_state()),
        }
    }

    /// Queue a token a scan read beyond the one it returns (the `..` after `1`): served next,
    /// as it would be read, with the cursor and consumed end the scan leaves.
    fn queue(&mut self, res: LexResult) {
        let at = (self.position.line, self.position.pos);
        self.memory.push(Recorded {
            res,
            cursor: at,
            prev_end: at,
            scan: None,
        });
    }

    /// Serve a recorded token as the read that scanned it left the lexer: its cursor, the
    /// end of the source consumed before it, and its mode.
    fn replay(&mut self, n: Recorded) -> LexResult {
        self.plain = None;
        self.token_at = usize::MAX;
        if self.replay_return.is_none() {
            self.replay_return = Some(
                self.seek_return
                    .take()
                    .unwrap_or((self.position.line, self.position.pos)),
            );
        }
        self.position.line = n.cursor.0;
        self.position.pos = n.cursor.1;
        self.prev_end.line = n.prev_end.0;
        self.prev_end.pos = n.prev_end.1;
        if let Some(scan) = n.scan {
            self.restore_scan_state(scan);
        }
        n.res
    }

    fn scan_state(&self) -> ScanState {
        ScanState {
            mode: self.mode.clone(),
            in_format_expr: self.in_format_expr,
            open_strings: self.open_strings.clone(),
            backtick_strip: self.backtick_strip.clone(),
        }
    }

    fn restore_scan_state(&mut self, st: ScanState) {
        self.mode = st.mode;
        self.in_format_expr = st.in_format_expr;
        self.open_strings = st.open_strings;
        self.backtick_strip = st.backtick_strip;
    }

    pub fn whitespace(&mut self) {
        while self.peek_token(" ") || self.peek_token("\t") {
            self.cont();
        }
    }

    fn none() -> LexResult {
        LexResult {
            has: LexItem::None,
            position: Position {
                file: crate::lexer::no_file(),
                line: 0,
                pos: 0,
            },
        }
    }

    /// Parse a character constant for the lexer.
    fn char(&mut self) {
        let pos = self.token_start();
        let mut res = String::new();
        while let Some(&c) = self.iter.peek() {
            if c == '\'' {
                self.next_char();
                let mut chars = res.chars();
                let code = if let Some(ch) = chars.next() {
                    if chars.next().is_some() {
                        self.err(Level::Error, "Expected only one character in constant");
                    }
                    ch as u32
                } else {
                    self.err(Level::Error, "Expected a character in constant");
                    0
                };
                return self.put(LexItem::Character(code), pos);
            }
            if c == '\\' {
                self.next_char();
                if !self.escape_seq(&mut res) {
                    break;
                }
            } else if c == '\n' {
                break;
            } else {
                res.push(c);
            }
            self.next_char();
        }
        self.err(Level::Fatal, "Character not correctly terminated");
        self.put_none()
    }

    fn escape_seq(&mut self, res: &mut String) -> bool {
        // Convention: escape_seq processes ONE designator char (peeked
        // by self.iter.peek()).  The caller's outer loop advances past
        // that char via self.next_char() AFTER escape_seq returns.  So
        // multi-char escapes (\xNN, \u{NNNN}) advance past every char
        // EXCEPT the last one (which the caller will skip).
        if let Some(&c) = self.iter.peek() {
            match c {
                // `` \` `` is a backtick: the one way a backtick literal can hold one, so a
                // block of text that quotes code can be one literal (`@FR-F-Escape`).
                '"' | '\'' | '\\' | '`' => res.push(c),
                // @PLN109 JSON: `\/` is a JSON escape for `/`; loft rejects it.
                '/' if self.json_strings => res.push('/'),
                't' => res.push('\t'),
                'r' => res.push('\r'),
                'n' | '\n' => res.push('\n'),
                '0' => res.push('\0'),
                'x' => {
                    // \xNN — two hex digits, ASCII range only (0x00-0x7F).
                    // Higher codepoints must use \u{NNNN} (a single
                    // \xFF byte isn't valid UTF-8 on its own).
                    self.next_char(); // consume 'x', now at first hex digit
                    let h1 = self.iter.peek().copied();
                    let h2 = h1.and_then(|_| {
                        self.next_char(); // consume first hex; now at second
                        self.iter.peek().copied()
                    });
                    // Don't advance past second hex — caller does.
                    if let (Some(d1), Some(d2)) = (h1, h2) {
                        if let (Some(v1), Some(v2)) = (d1.to_digit(16), d2.to_digit(16)) {
                            let byte = (v1 << 4) | v2;
                            if byte < 0x80 {
                                res.push(char::from(byte as u8));
                            } else {
                                self.err(
                                    Level::Error,
                                    "\\xNN escape only supports ASCII (00-7F); use \\u{NN} for higher codepoints",
                                );
                                res.push('?');
                            }
                        } else {
                            self.err(Level::Error, "\\xNN escape requires two hex digits");
                            res.push('?');
                        }
                    } else {
                        self.err(Level::Error, "\\xNN escape requires two hex digits");
                        res.push('?');
                    }
                }
                'u' => {
                    // \u{NNNN} — Unicode codepoint, 1-6 hex digits, must
                    // be a valid Unicode scalar value (excludes surrogates).
                    self.next_char(); // consume 'u', now at '{' (loft) or first hex (JSON)
                    if self.iter.peek() != Some(&'{') {
                        // @PLN109 JSON mode: `\uXXXX` (four hex, no braces) with
                        // surrogate-pair combining.  loft's own form needs `\u{…}`.
                        if self.json_strings {
                            self.json_unicode_escape(res);
                            return true;
                        }
                        self.err(Level::Error, "\\u escape requires \\u{NNNN} form");
                        res.push('?');
                        return true;
                    }
                    self.next_char(); // consume '{', now at first hex digit
                    let mut hex = String::new();
                    while let Some(&ch) = self.iter.peek() {
                        if ch.is_ascii_hexdigit() {
                            hex.push(ch);
                            self.next_char();
                        } else {
                            break;
                        }
                    }
                    // Iterator now at '}' (or some other char if malformed).
                    // Don't advance past '}' — caller does.
                    if self.iter.peek() != Some(&'}') {
                        self.err(Level::Error, "\\u{NNNN} escape requires closing brace");
                        res.push('?');
                        return true;
                    }
                    if hex.is_empty() || hex.len() > 6 {
                        self.err(Level::Error, "\\u{NNNN} escape requires 1-6 hex digits");
                        res.push('?');
                        return true;
                    }
                    if let Ok(cp) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(cp) {
                            res.push(ch);
                        } else {
                            self.err(
                                Level::Error,
                                "\\u{NNNN} escape is not a valid Unicode codepoint",
                            );
                            res.push('?');
                        }
                    } else {
                        self.err(Level::Error, "\\u{NNNN} escape has invalid hex");
                        res.push('?');
                    }
                }
                _ => {
                    self.err(Level::Error, "Unknown escape sequence");
                    res.push('?');
                }
            }
            true
        } else {
            false
        }
    }

    /// @PLN109 — decode a JSON `\uXXXX` escape (four hex digits, no braces),
    /// already positioned past the `u`, with surrogate-pair combining.  Follows
    /// the [`escape_seq`](Self::escape_seq) convention: on return the iterator's
    /// peek is at the LAST consumed hex digit (the caller's outer loop skips it).
    /// Pushes the decoded scalar, or `\u{FFFD}` + a diagnostic for a malformed or
    /// unpaired-surrogate escape.
    fn json_unicode_escape(&mut self, res: &mut String) {
        let Some(cp) = self.read_hex4() else {
            self.err(Level::Error, "\\uXXXX escape requires four hex digits");
            res.push('\u{FFFD}');
            return;
        };
        // Not a surrogate — a direct Unicode scalar value.
        if !(0xD800..=0xDFFF).contains(&cp) {
            if let Some(ch) = char::from_u32(cp) {
                res.push(ch);
            } else {
                self.err(Level::Error, "\\uXXXX escape is not a valid codepoint");
                res.push('\u{FFFD}');
            }
            return;
        }
        // A low surrogate cannot lead a pair.
        if cp >= 0xDC00 {
            self.err(Level::Error, "\\uXXXX unpaired low surrogate");
            res.push('\u{FFFD}');
            return;
        }
        // High surrogate: require a following `\uXXXX` low surrogate.  Peek is at
        // this high surrogate's 4th hex; consume it, then match `\ u X X X X`.
        self.next_char(); // consume the high surrogate's 4th hex digit
        let saw_backslash = self.iter.peek() == Some(&'\\');
        let paired = saw_backslash && {
            self.next_char(); // consume '\'
            self.iter.peek() == Some(&'u')
        };
        if !paired {
            self.err(Level::Error, "\\uXXXX unpaired high surrogate");
            res.push('\u{FFFD}');
            // We over-read: peek is now PAST the escape (at the char after the 4th
            // hex, or after a stray `\`), not AT its last char.  Signal `string()` to
            // skip its post-escape advance so the next byte (e.g. the closing `"`,
            // matching the old scanner's `Ok(Str("\u{FFFD}"))`) is not swallowed.
            self.json_over_read = true;
            return;
        }
        self.next_char(); // consume 'u', now at the low surrogate's first hex
        match self.read_hex4() {
            Some(low) if (0xDC00..=0xDFFF).contains(&low) => {
                let c = 0x1_0000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                res.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
            }
            Some(low) => {
                // High surrogate followed by a `\uXXXX` that is NOT a low
                // surrogate: the high is lone (U+FFFD), and the second escape
                // decodes as its OWN codepoint — a BMP scalar (`A` → `A`),
                // or U+FFFD if it too is a surrogate.  Matches the old byte-scanner,
                // which left the second `\uXXXX` for the next pass rather than
                // swallowing it.
                self.err(
                    Level::Error,
                    "\\uXXXX high surrogate not followed by a low surrogate",
                );
                res.push('\u{FFFD}');
                if (0xD800..=0xDFFF).contains(&low) {
                    res.push('\u{FFFD}');
                } else {
                    res.push(char::from_u32(low).unwrap_or('\u{FFFD}'));
                }
            }
            None => {
                self.err(
                    Level::Error,
                    "\\uXXXX high surrogate not followed by a low surrogate",
                );
                res.push('\u{FFFD}');
            }
        }
    }

    /// Read exactly four hex digits, consuming the first three and leaving the
    /// iterator's peek at the fourth (the [`escape_seq`](Self::escape_seq)
    /// last-char convention).  Returns `None` if four hex digits do not follow.
    fn read_hex4(&mut self) -> Option<u32> {
        let mut val: u32 = 0;
        for i in 0..4 {
            let d = self.iter.peek().and_then(|c| c.to_digit(16))?;
            val = (val << 4) | d;
            if i < 3 {
                self.next_char(); // leave peek at the 4th digit
            }
        }
        Some(val)
    }

    /// Parse a string for the lexer.
    fn string(&mut self, pos: Position) {
        self.token_at = self.line_at + self.iter.at;
        let mut res = String::new();
        // Whether everything read so far was one run of plain text — `Self::plain`.
        let mut plain = true;
        loop {
            self.take_run(&mut res);
            let Some(&c) = self.iter.peek() else {
                break;
            };
            if c == '"' {
                self.mode = Mode::Code;
                self.next_char();
                if plain {
                    self.plain = u32::try_from(res.len()).ok();
                }
                return self.put_string(res, pos);
            }
            plain = false;
            if c == '\\' {
                self.next_char();
                if !self.escape_seq(&mut res) {
                    break;
                }
                // @PLN109: an unpaired `\uXXXX` high surrogate over-read past its 4th
                // hex; the char iterator is already at the next char, so skip the
                // shared advance below (which would swallow it — e.g. the closing `"`).
                if self.json_over_read {
                    self.json_over_read = false;
                    continue;
                }
            } else if c == '\n' {
                break;
            } else if c == '{' && self.interpolate_strings {
                self.next_char();
                // `@FR-F-Escape` — `{{` is one literal `{`; the second is consumed below.
                if let Some('{') = self.iter.peek() {
                    res.push(c);
                } else if let Some('}') = self.iter.peek() {
                    // `{}` — a hole with nothing in it, almost always a literal pair of braces.
                    // Said here, and read on as that pair, so the rest of the line still parses.
                    self.empty_hole();
                    res.push_str("{}");
                } else if !self.hole_closes_on_this_line() {
                    // Say it here, where the `{` is, and carry on as though the author
                    // had written `{{` — which is the fix offered.  Opening a hole that
                    // cannot close hands the rest of the line to the wrong scanner, and
                    // that is what turned one mistake into six diagnostics.
                    self.unclosed_hole();
                    res.push('{');
                    continue;
                } else {
                    self.mode = Mode::Formatting;
                    self.in_format_expr = true;
                    self.open_strings.push(StrKind::Plain);
                    return self.put_string(res, pos);
                }
            } else if c == '}' && self.interpolate_strings {
                self.next_char();
                if let Some('}') = self.iter.peek() {
                    res.push(c);
                } else {
                    self.unescaped_brace();
                }
            } else {
                // A control character: the one kind of literal content a run stops at.
                res.push(c);
            }
            self.next_char();
        }
        self.err(Level::Fatal, "String not correctly terminated");
        self.put_none()
    }

    /// Scan a string literal that appears as an expression inside a `{...}` format slot.
    ///
    /// When `escaped_delim` is false (opened by bare `"`), the string closes on
    /// a bare `"` and `\"` is a normal escape producing a literal quote.  This
    /// is the path used by `.loft` source files: `"text {"inner \"quoted\""}"`.
    ///
    /// When `escaped_delim` is true (opened by `\"`), the string closes on `\"`
    /// as well as bare `"`.  This preserves backward compatibility with Rust
    /// test macros where the source already has the outer quotes escaped:
    /// `"text {\"inner\"}"`.
    /// Finish a nested string literal.
    ///
    /// `Mode::Code` because the STRING is complete: its own `parse_string` loops
    /// while the mode is `Formatting`, so leaving it there would make it hunt
    /// for a hole that belongs to the string outside it. The parser puts the
    /// mode back to `Formatting` when it is done with the expression, and that
    /// is what lets the outer `}` resume the outer string.
    ///
    /// `in_format_expr` stays TRUE: the format expression this literal sits in
    /// is still open, so a following `"` opens another nested string rather than
    /// closing the outer one. On the resumed path a `}` has just cleared it, and
    /// that is exactly the case this restores.
    /// Finish a backtick literal. Same rule as [`close_nested`], because a
    /// `` `…` `` written inside a `{…}` is a nested literal in exactly the way a
    /// `"…"` is: the enclosing format expression is still open, so the mode must
    /// keep describing THAT string and a following `"` or `` ` `` must still open
    /// a nested literal rather than close something. Resetting to `Code`
    /// unconditionally is what made a backtick unusable inside an interpolation
    /// at all — even `` "{`abc`}" ``, with no hole of its own.
    fn close_backtick(&mut self, res: String, pos: Position, nested: bool, resumed: bool) {
        self.backtick_strip.pop();
        if nested {
            return self.close_nested(res, pos, resumed);
        }
        self.mode = Mode::Code;
        self.put_string(res, pos)
    }

    fn close_nested(&mut self, res: String, pos: Position, resumed: bool) {
        if resumed {
            self.mode = Mode::Code;
        }
        self.in_format_expr = true;
        self.put_string(res, pos)
    }

    fn string_nested(&mut self, escaped_delim: bool, resumed: bool) {
        let pos = self.token_start();
        let mut res = String::new();
        while let Some(&c) = self.iter.peek() {
            if c == '"' {
                // Bare " always closes the nested string literal.
                self.next_char();
                return self.close_nested(res, pos, resumed);
            }
            if c == '\\' {
                self.next_char(); // consume '\'
                if escaped_delim && let Some(&'"') = self.iter.peek() {
                    // Opened by \" → \" also closes.
                    self.next_char();
                    return self.close_nested(res, pos, resumed);
                }
                // Normal escape sequence (including \" when !escaped_delim).
                if !self.escape_seq(&mut res) {
                    break;
                }
            } else if c == '\n' {
                break;
            } else if c == '{' && self.interpolate_strings {
                // A nested string interpolates like any other (`@FR-F-Interp`). Without this its
                // `{…}` was copied out as text, so `"{"{y}"}"` printed `{y}` —
                // no error, no warning, a plausible wrong VALUE that survived
                // being consumed.
                self.next_char();
                if let Some('{') = self.iter.peek() {
                    res.push(c);
                } else if let Some('}') = self.iter.peek() {
                    self.empty_hole();
                    res.push_str("{}");
                } else if !self.hole_closes_on_this_line() {
                    self.unclosed_hole();
                    res.push('{');
                    continue;
                } else {
                    self.mode = Mode::Formatting;
                    self.in_format_expr = true;
                    self.open_strings.push(StrKind::Nested(escaped_delim));
                    return self.put_string(res, pos);
                }
            } else if c == '}' && self.interpolate_strings {
                self.next_char();
                if let Some('}') = self.iter.peek() {
                    res.push(c);
                } else {
                    // Reached only with no hole open in THIS string — the outer
                    // `}` is consumed by the token path, never here.
                    self.unescaped_brace();
                }
            } else {
                res.push(c);
            }
            self.next_char();
        }
        self.err(
            Level::Fatal,
            "Nested string literal not correctly terminated",
        );
        self.put_none()
    }

    /// Advance to the next source line inside a multi-line backtick string.
    /// Returns false at end-of-file.
    fn advance_line(&mut self) -> bool {
        if let Some(line_result) = self.lines.next() {
            match line_result {
                Ok(ln) => {
                    self.enter_line(ln);
                    self.position.line += 1;
                    self.position.pos = 1;
                    true
                }
                Err(_) => false,
            }
        } else {
            false
        }
    }

    /// Consume the leading spaces of the line just entered inside a backtick literal,
    /// and answer what survives its dedent.
    ///
    /// **The dedent rule is the FIRST CONTENT LINE's indentation.**  That many leading
    /// spaces come off every line; a line indented LESS than the base loses all of its
    /// own and comes out flush, which is the only answer that cannot leave it further
    /// right than a sibling that was indented past it.  A tab-indented line is untouched
    /// — a tab is not a space, so there is nothing to count.
    ///
    /// It reads off the first content line because that is the only anchor a literal
    /// with an interpolation has: an interpolation hole hands the text so far to the
    /// parser before the closing backtick is reached, whereas the first content line's
    /// column is known before any hole can occur, so holed and unholed literals answer
    /// alike (loft#990).
    ///
    /// A BLANK line settles nothing — a template may open with one, and taking its zero
    /// indentation as the anchor would switch the dedent off for the whole block.  Nor
    /// does the CLOSING line: it is dropped when it holds only whitespace, so it is not
    /// content either.  The line the opening backtick sits on cannot be an anchor at
    /// all: it starts wherever that backtick ended, so its indentation is the
    /// statement's, not the block's.
    fn backtick_line_start(&mut self) -> String {
        let mut spaces = 0usize;
        while let Some(&' ') = self.iter.peek() {
            spaces += 1;
            self.next_char();
        }
        // Peek decides what this line IS, and every case is settled right here: a
        // special character or ordinary text means content, the closing backtick means
        // the last line, and end-of-line means blank.
        let settles = !matches!(self.iter.peek(), None | Some('`'));
        let strip = match self.backtick_strip.last_mut() {
            Some(slot) => {
                if settles && slot.is_none() {
                    *slot = Some(spaces);
                }
                slot.unwrap_or(0)
            }
            None => 0,
        };
        " ".repeat(spaces.saturating_sub(strip))
    }

    /// Drop a final line that holds only whitespace, and the newline before it.
    ///
    /// The closing backtick's own line is layout, not content — `` `\n  a\n  ` `` is
    /// one line of text.  [`backtick_string`](Lexer::backtick_string) has always said so
    /// for a literal it scans in one piece; a RESUMED segment needs it said again, which
    /// is why a holed block kept a trailing run of spaces nothing asked for (loft#990).
    fn drop_trailing_blank_line(text: &str) -> &str {
        match text.rfind('\n') {
            Some(nl) if text[nl + 1..].chars().all(|c| c == ' ' || c == '\t') => &text[..nl],
            _ => text,
        }
    }

    /// Scan a backtick string literal: `` `...` ``.
    ///
    /// Multi-line, supports `{expr}` interpolation and `{{`/`}}` escaping.
    /// Bare `"` is literal (no escaping needed).  `\` escapes work as usual.
    /// Closes on the next `` ` ``.
    ///
    /// **Indent stripping:** the FIRST CONTENT LINE's indentation defines the base;
    /// that many leading spaces are removed from every line of the content.  The
    /// first line (on the same line as the opening `` ` ``) and the last line (on the
    /// same line as the closing `` ` ``) are trimmed if they contain only whitespace.
    /// [`backtick_line_start`](Lexer::backtick_line_start) applies it, one line at a
    /// time as the line is entered — which is what lets a literal with an
    /// interpolation in it be dedented at all (loft#990).
    fn backtick_string(&mut self, nested: bool) {
        let pos = self.token_start();
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();

        loop {
            match self.iter.peek() {
                Some(&'`') => {
                    self.next_char();
                    lines.push(cur);
                    // Each line arrived already dedented — `backtick_line_start` took
                    // its share off as the line was entered.  What is left here is the
                    // two layout lines: the opening backtick's and the closing one's,
                    // each dropped when it holds only whitespace.
                    let mut result = String::new();
                    for (i, line) in lines.iter().enumerate() {
                        if i == 0 {
                            // First line: content after opening backtick on same line.
                            if !line.trim().is_empty() {
                                result += line;
                            }
                            continue;
                        }
                        // Last line before closing backtick: skip if whitespace-only.
                        if i == lines.len() - 1 && line.trim().is_empty() {
                            continue;
                        }
                        if !result.is_empty() {
                            result.push('\n');
                        }
                        result += line;
                    }
                    return self.close_backtick(result, pos, nested, false);
                }
                Some(&'{') => {
                    self.next_char();
                    if let Some('{') = self.iter.peek() {
                        cur.push('{');
                    } else if !self.hole_closes_on_this_line() {
                        self.unclosed_hole();
                        cur.push('{');
                        continue;
                    } else {
                        // Enter format interpolation — return what we have so far.
                        lines.push(std::mem::take(&mut cur));
                        let mut result = String::new();
                        for (i, line) in lines.iter().enumerate() {
                            if i == 0 && line.trim().is_empty() {
                                continue;
                            }
                            if !result.is_empty() {
                                result.push('\n');
                            }
                            result += line;
                        }
                        self.mode = Mode::Formatting;
                        self.in_format_expr = true;
                        self.open_strings.push(StrKind::Backtick(nested));
                        return self.put_string(result, pos);
                    }
                }
                Some(&'}') => {
                    self.next_char();
                    if let Some('}') = self.iter.peek() {
                        cur.push('}');
                    } else {
                        self.unescaped_brace();
                    }
                }
                Some(&'\\') => {
                    self.next_char();
                    if !self.escape_seq(&mut cur) {
                        self.backtick_strip.pop();
                        self.err(Level::Fatal, "Backtick string not correctly terminated");
                        return self.put_none();
                    }
                }
                Some(&c) => {
                    cur.push(c);
                }
                None => {
                    // End of line — advance to next line.
                    lines.push(std::mem::take(&mut cur));
                    if !self.advance_line() {
                        self.backtick_strip.pop();
                        self.err(Level::Fatal, "Backtick string not correctly terminated");
                        return self.put_none();
                    }
                    // The dedent comes off here, at the line start, where the leading
                    // spaces are — not at the close, which a hole never reaches.
                    cur = self.backtick_line_start();
                    while let Some(&c) = self.iter.peek() {
                        if c == '`' || c == '{' || c == '}' || c == '\\' {
                            break;
                        }
                        cur.push(c);
                        self.next_char();
                    }
                    continue; // don't call next_char — we're positioned at the special char
                }
            }
            self.next_char();
        }
    }

    /// Resume a backtick string after a `}` closes a format expression.
    /// Called from the `}` token handler when the backtick string owns the
    /// format context.
    fn backtick_string_resume(&mut self, nested: bool) {
        let pos = self.token_start();
        let mut cur = String::new();
        loop {
            match self.iter.peek() {
                Some(&'`') => {
                    self.next_char();
                    // The closing backtick's own line is layout: drop it when it holds
                    // only whitespace, exactly as the unresumed scanner does.
                    let cur = Self::drop_trailing_blank_line(&cur).to_string();
                    return self.close_backtick(cur, pos, nested, true);
                }
                Some(&'{') => {
                    self.next_char();
                    if let Some('{') = self.iter.peek() {
                        cur.push('{');
                    } else if !self.hole_closes_on_this_line() {
                        self.unclosed_hole();
                        cur.push('{');
                        continue;
                    } else {
                        self.mode = Mode::Formatting;
                        self.in_format_expr = true;
                        self.open_strings.push(StrKind::Backtick(nested));
                        return self.put_string(cur, pos);
                    }
                }
                Some(&'}') => {
                    self.next_char();
                    if let Some('}') = self.iter.peek() {
                        cur.push('}');
                    } else {
                        self.unescaped_brace();
                    }
                }
                Some(&'\\') => {
                    self.next_char();
                    if !self.escape_seq(&mut cur) {
                        self.backtick_strip.pop();
                        self.err(Level::Fatal, "Backtick string not correctly terminated");
                        return self.put_none();
                    }
                }
                Some(&c) => {
                    cur.push(c);
                }
                None => {
                    cur.push('\n');
                    if !self.advance_line() {
                        self.backtick_strip.pop();
                        self.err(Level::Fatal, "Backtick string not correctly terminated");
                        return self.put_none();
                    }
                    // Same dedent, same place: a segment after a hole is still made of
                    // the literal's own lines.
                    cur += &self.backtick_line_start();
                    continue;
                }
            }
            self.next_char();
        }
    }

    fn next_char(&mut self) {
        self.iter.next();
        self.position.pos += 1;
    }

    /// Move the plain text at the cursor into `res` — [`LineCursor::plain_run`].  A literal
    /// is usually one such run and its closing quote, and is then read with one copy into
    /// one allocation of its own size.
    #[inline]
    fn take_run(&mut self, res: &mut String) {
        let (run, chars) = self.iter.plain_run(self.interpolate_strings);
        let bytes = run.len();
        if bytes > 0 {
            res.push_str(run);
            self.iter.step_over(bytes);
            self.position.pos += chars as u32;
        }
    }

    /// A number written as decimal digits alone — the usual one — read off the line
    /// without building its text.  `false`, with nothing consumed, when something follows
    /// the digits that could belong to the literal (a fraction, an exponent, a separator,
    /// a base marker, a suffix) or when the value is out of range: [`Self::number`] then
    /// reads it in full and says what is wrong with it.
    fn decimal(&mut self, pos: Position) -> bool {
        let (digits, after) = self.iter.digits();
        if matches!(after, Some(b'.' | b'_' | b'a'..=b'z' | b'A'..=b'Z')) {
            return false;
        }
        let Some(&first) = digits.first() else {
            return false;
        };
        let start_zero = first == b'0';
        let len = digits.len();
        let mut value: u64 = 0;
        for &digit in digits {
            let Some(next) = value
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(digit - b'0')))
            else {
                return false;
            };
            value = next;
        }
        if value > i64::MAX as u64 {
            return false;
        }
        self.iter.step_over(len);
        self.position.pos += len as u32;
        self.plain = u32::try_from(len).ok();
        self.ret_number(value, pos, start_zero);
        true
    }

    /// Scan a run of digits and return the digit string (with any `_`
    /// separators stripped) together with the size of each digit group the
    /// separators carve out.  L11: a `_` is accepted only *between two
    /// digits*; a misplaced `_` (trailing, doubled, or next to a radix
    /// prefix / `.` / `e`) is a hard error.  A leading `_` never reaches
    /// here — `_1` lexes as an identifier.  The group sizes let `number()`
    /// lint non-thousands grouping on the decimal integer part.
    fn get_number(&mut self) -> (String, Vec<usize>) {
        let mut number = String::new();
        let mut hex = false;
        let mut groups: Vec<usize> = Vec::new();
        let mut group_start = 0usize; // number.len() at the last separator
        let mut prev_was_digit = false; // was the last CONSUMED char a (hex)digit?
        while let Some(&c) = self.iter.peek() {
            if c.is_ascii_digit() {
                number.push(c);
                self.next_char();
                prev_was_digit = true;
            } else if matches!(c, 'x' | 'b' | 'o') && !hex && number == "0" {
                // A base marker belongs to the literal only directly after a leading `0`
                // — `0x1f`, `0b1010`, `0o17`.  Elsewhere the letter is the next token, and
                // the three must agree about that: while `b` and `o` were taken anywhere
                // in a number, `{10:6b}` scanned `6b`, failed to parse it and reported
                // "Problem parsing number", so a width could be written before `x` but
                // never before `b` or `o`.
                hex = c == 'x';
                number.push(c);
                self.next_char();
                prev_was_digit = false;
            } else if hex && (('a'..='f').contains(&c) || ('A'..='F').contains(&c)) {
                number.push(c);
                self.next_char();
                prev_was_digit = true;
            } else if c == '_' {
                // Digit separator (L11): valid only between two digits.
                self.next_char();
                let next_is_digit = self
                    .iter
                    .peek()
                    .is_some_and(|&n| n.is_ascii_digit() || (hex && n.is_ascii_hexdigit()));
                if prev_was_digit && next_is_digit {
                    groups.push(number.len() - group_start);
                    group_start = number.len();
                } else {
                    self.err(
                        Level::Error,
                        "Misplaced '_' in number literal — separators go between digits",
                    );
                    // Swallow the rest of a `_` run so `1__0` is one error, not one per `_`.
                    while self.iter.peek() == Some(&'_') {
                        self.next_char();
                    }
                }
                prev_was_digit = false;
            } else {
                break;
            }
        }
        groups.push(number.len() - group_start);
        (number, groups)
    }

    /// Parse a number for the lexer.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn number(&mut self) {
        let pos = self.token_start();
        if self.decimal(pos) {
            return;
        }
        let (mut val, int_groups) = self.get_number();
        // L11 thousands-grouping lint: warn (but still accept) when decimal `_`
        // separators don't carve standard 3-digit groups — the leftmost group
        // may be 1-3 digits, every group after it must be exactly 3.  Skipped for
        // hex/bin/oct (those group by 4/8, not 3) and for un-separated numbers.
        if int_groups.len() > 1
            && !val.starts_with("0x")
            && !val.starts_with("0b")
            && !val.starts_with("0o")
            && (int_groups[0] > 3 || int_groups[1..].iter().any(|&g| g != 3))
        {
            self.err_coded(
                Level::Warning,
                "digit-separator-grouping",
                "Digit separators '_' are not on thousands boundaries (expected groups of 3)",
            );
            self.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "regroup the separators in threes".to_string(),
                condition: Some(
                    "you meant thousands — a different grouping may be deliberate".to_string(),
                ),
                edit: None,
                concept: "numeric literals",
                concept_ref: "@F3",
            });
        }
        let mut f = false;
        // P195: when the previous emitted token was a `.` (field
        // access), the current number is a tuple/struct field index —
        // never a float.  `n.v.0.0` must lex as `n`, `.`, `v`, `.`,
        // `0`, `.`, `0` instead of `n`, `.`, `v`, `.`, `0.0`.
        let prev_was_field_dot = matches!(&self.peek.has, LexItem::Token(t) if *t == ".");
        // @FR-G-Lex-Num: the `..` or `.` after a number is a token of its own, queued at the
        // position where its text starts, so no two tokens share a position.  A scan that
        // steps token by token measures its progress by that: pass 1's skip over the braces
        // of a type declared below read a shared position as no progress and stopped inside
        // the literal (loft#2679).
        let dot_at = self.position;
        if let Some('.') = self.iter.peek() {
            self.next_char();
            if let Some('.') = self.iter.peek() {
                self.next_char();
                self.link = self.memory.len();
                self.queue(LexResult::new(LexItem::Token(".."), dot_at));
                // Through `ret_number`, NOT a bare `u32` parse (loft#1559).  This
                // short-circuit is taken when a number is followed by `..`, and parsing it
                // as `u32` skipped the width split every other integer literal goes
                // through: `3000000000..` became `Integer(3000000000u32)`, which the
                // parser narrowed to `Value::Int(-1294967296)`, so `for i in 3000000000..N`
                // started 2^32 below where it says and ran unbounded, while a NEGATIVE
                // start flipped sign and ran zero times.  Both silent, on both backends.
                return if let Ok(r) = val.parse::<u64>() {
                    self.ret_number(r, pos, val.starts_with('0'))
                } else {
                    self.err(
                        Level::Error,
                        "Integer literal out of range (exceeds i64::MAX)",
                    );
                    self.ret_number(0, pos, false)
                };
            }
            // A letter or `_` after the dot starts a method or a field (`5.abs()`, `5.tri()`),
            // never a float fraction: no decimal literal has one there.  Read as a float, the
            // receiver was refused with "Problem parsing float" while `(5).tri()` and `x.tri()`
            // worked.
            let member_dot = self
                .iter
                .peek()
                .is_some_and(|c| c.is_alphabetic() || *c == '_');
            if prev_was_field_dot || member_dot {
                // P195 + P234: when the previous emitted token was a `.`
                // (field access), the current number is a tuple/struct
                // field index — NEVER a float fragment.  This covers two
                // shapes:
                //   - `n.v.0.0` → `n`, `.`, `v`, `.`, `0`, `.`, `0`
                //     (P195 — nested tuple index access).
                //   - `r.0.x`   → `r`, `.`, `0`, `.`, `x`
                //     (P234 — struct field access through a tuple
                //     element).  Without this branch, `0.x` was
                //     greedily consumed as a malformed float literal
                //     and rejected with "Problem parsing float".
                // Either way: emit the leading integer, queue the `.`
                // so the next `cont()` returns it as a separator, and
                // the following token (digit, identifier, or whatever)
                // re-lexes fresh.
                self.link = self.memory.len();
                self.queue(LexResult::new(LexItem::Token("."), dot_at));
                // Through `ret_number` for the same reason as the `..` site above: one
                // home for what an integer literal's token is.  A tuple index this large is
                // out of range for every tuple, and the three projection sites read it with
                // `has_long`, which matches both widths — so it reaches the out-of-range
                // refusal instead of being silently wrapped into a small index.
                return if let Ok(r) = val.parse::<u64>() {
                    self.ret_number(r, pos, val.starts_with('0'))
                } else {
                    self.err(
                        Level::Error,
                        "Integer literal out of range (exceeds i64::MAX)",
                    );
                    self.ret_number(0, pos, false)
                };
            }
            val.push('.');
            f = true;
            let (part, _) = self.get_number();
            if part.is_empty() {
                self.err(Level::Error, "Problem parsing float");
                return self.put_none();
            }
            val += &part;
        }
        // Exponent: accept both `e` and `E`, and a `+` or `-` sign — the full
        // JSON/IEEE form (`1E5`, `1e+5`).  Harmless for normal loft (no `<digit>E`
        // literal exists today; hex `0x1E` is consumed in get_number before here).
        // The `val` string is normalised to lowercase `e` for the f64/f32 parse.
        // An `e` is an exponent only where a digit follows it, after an optional sign: any
        // other `e` is no part of the number.  A hole's spec is text the type's `operator
        // to_text` reads (`@FR-F-Spec`), so `{m:>8eur}` is a width and `eur`, where reading
        // `8e` as an exponent refused it (@PLN236 P5-D3); in code a glued `e` is still refused,
        // as the suffix or the token after the number.
        let exponent = {
            let mut ahead = self.iter.rest();
            matches!(ahead.next(), Some('e' | 'E')) && {
                let mut c = ahead.next();
                if matches!(c, Some('-' | '+')) {
                    c = ahead.next();
                }
                c.is_some_and(|d| d.is_ascii_digit())
            }
        };
        if exponent {
            f = true;
            val.push('e');
            self.next_char();
            if let Some(sign @ ('-' | '+')) = self.iter.peek().copied() {
                self.next_char();
                val.push(sign);
            }
            let (exp, _) = self.get_number();
            if exp.is_empty() {
                self.err(Level::Error, "Problem parsing float");
                return self.put_none();
            }
            val += &exp;
        }
        if f {
            // loft#1146 — `f` is the ONLY suffix a decimal literal takes (LOFT_LITERALS.md § Literals),
            // so any other letter glued to one is a suffix the author guessed.  Left to the
            // parser it became "Expect token ;", which names nothing: the `s` was lexed as a
            // separate identifier and the reader was told a semicolon was missing.  Say what
            // the suffix set is, here, where the two characters are still adjacent.
            if let Some(&c) = self.iter.peek()
                && c.is_ascii_alphabetic()
                && c != 'f'
                && c != 'd'
            {
                let mut bad = String::new();
                while let Some(&n) = self.iter.peek() {
                    if n.is_ascii_alphanumeric() || n == '_' {
                        bad.push(n);
                        self.next_char();
                    } else {
                        break;
                    }
                }
                // Consuming the run emits one diagnostic instead of leaving a stray
                // identifier to trigger a cascading `Expect token ;`.
                self.err(
                    Level::Error,
                    &format!(
                        "`{bad}` is not a numeric suffix; write `f` for a `single` literal (`1.5f`) or `d` for a `float` (`1.5d`) — a bare decimal literal is a `float`, and a `single` in a `#width 32` file"
                    ),
                );
            }
            if let Some('f') = self.iter.peek() {
                self.next_char();
                if let Ok(r) = val.parse::<f32>() {
                    self.put(LexItem::Single(r), pos)
                } else {
                    self.err(Level::Error, "Problem parsing single float");
                    self.put(LexItem::Single(0.0), pos)
                }
            } else if self.wide_suffixes
                && let Some('d') = self.iter.peek()
            {
                self.next_char();
                if let Ok(r) = val.parse::<f64>() {
                    self.put(LexItem::Double(r), pos)
                } else {
                    self.err(Level::Error, "Problem parsing float");
                    self.put(LexItem::Double(0.0), pos)
                }
            } else if let Ok(r) = val.parse::<f64>() {
                self.put(LexItem::Float(r, val.starts_with('0')), pos)
            } else {
                self.err(Level::Error, "Problem parsing float");
                self.put(LexItem::Float(0.0, val.starts_with('0')), pos)
            }
        } else if let Some(short) = val.strip_prefix("0x") {
            let res = if let Some(r) = hex_parse(short) {
                r
            } else {
                self.err(Level::Error, "Problem parsing hex number");
                0
            };
            if !self.wide_suffix(res, pos) {
                self.ret_number(res, pos, false);
            }
        } else if let Some(short) = val.strip_prefix("0b") {
            let res = if let Some(r) = bin_parse(short) {
                r
            } else {
                self.err(Level::Error, "Problem parsing binary number");
                0
            };
            if !self.wide_suffix(res, pos) {
                self.ret_number(res, pos, false);
            }
        } else if let Some(short) = val.strip_prefix("0o") {
            let res = if let Some(r) = oct_parse(short) {
                r
            } else {
                self.err(Level::Error, "Problem parsing octal number");
                0
            };
            if !self.wide_suffix(res, pos) {
                self.ret_number(res, pos, false);
            }
        } else if let Ok(r) = val.parse::<u64>() {
            // An integer literal takes no suffix (@C54.D): its width comes from the binding
            // or parameter type, or from `as`.  A letter glued to one (`34u8`) is named here,
            // while the two are still adjacent, and consumed — left to the parser it was a
            // separate identifier and the reader was told a `;` was missing.
            // Not inside a format hole: a spec such as `{n:08x}` reads a width then a letter.
            // `l` is the one suffix an integer literal takes: 64-bit in a file under
            // the 32-bit regime, where a plain literal is an `i32`.  No format spec is `l`
            // (`d b o x X e j`), so it is read inside a `{…}` hole too.
            if self.wide_suffix(r, pos) {
                return;
            }
            if !self.in_format_expr
                && let Some(&c) = self.iter.peek()
                && c.is_ascii_alphabetic()
            {
                let mut bad = String::new();
                while let Some(&n) = self.iter.peek() {
                    if n.is_ascii_alphanumeric() || n == '_' {
                        bad.push(n);
                        self.next_char();
                    } else {
                        break;
                    }
                }
                let msg = if bad == "f" || bad == "d" {
                    format!(
                        "`{val}{bad}`: a float literal needs a decimal point — write `{val}.0{bad}`"
                    )
                } else {
                    format!(
                        "`{val}{bad}`: an integer literal takes no suffix — its width comes from \
                         where it goes: write `{val} as {bad}`, or give the binding the type \
                         (`x: {bad} = {val}`); `l` is the one suffix, for a 64-bit literal"
                    )
                };
                self.err(Level::Error, &msg);
            }
            self.ret_number(r, pos, val.starts_with('0'))
        } else {
            self.err(Level::Error, "Problem parsing number");
            self.ret_number(0, pos, false)
        }
    }

    /// `l` after an integer literal (decimal, `0x`, `0b`, `0o`) makes it 64-bit in a
    /// file under the 32-bit regime, where a plain literal is an `i32`: `4294967295l`,
    /// `0xFF000000l`.  Not when the `l` begins a longer word.  Answers whether it was there,
    /// the literal then put as `LexItem::Wide`.
    fn wide_suffix(&mut self, r: u64, pos: Position) -> bool {
        if !self.wide_suffixes
            || self.iter.peek() != Some(&'l')
            || self
                .iter
                .rest()
                .nth(1)
                .is_some_and(|n| n.is_ascii_alphanumeric() || n == '_')
        {
            return false;
        }
        self.next_char();
        if r > i64::MAX as u64 {
            self.err(
                Level::Error,
                "Integer literal out of range (exceeds i64::MAX)",
            );
            self.put(LexItem::Wide(0), pos);
        } else {
            self.put(LexItem::Wide(r), pos);
        }
        true
    }

    fn ret_number(&mut self, r: u64, p: Position, start_zero: bool) {
        // Post-2c round 10c: `integer` is 8 bytes.  Values > i64::MAX
        // (impossible to represent in i64) are rejected; values up to
        // i32::MAX are emitted as LexItem::Integer, larger values as
        // LexItem::Long so the parser carries the full i64 payload
        // through to `Value::Long`.  Both land in a wide Type::Integer
        // at the parser layer — the distinction is only about how
        // many bytes of bytecode the literal consumes.
        let i32_max = u64::from(i32::MAX as u32);
        let i64_max = i64::MAX as u64;
        if r > i64_max {
            self.err(
                Level::Error,
                "Integer literal out of range (exceeds i64::MAX)",
            );
            self.put(LexItem::Integer(0, start_zero), p)
        } else if r > i32_max {
            self.put(LexItem::Long(r), p)
        } else {
            self.put(LexItem::Integer(r as u32, start_zero), p)
        }
    }

    pub fn parse_string(&mut self, string: &str, filename: &str) {
        self.virtual_files
            .insert(filename.to_string(), Kept::new(string, false));
        self.switch(filename);
    }

    /// Serve `files` from memory: the files a page hands the module (`wasm_entry`), which has
    /// no file system of its own.
    pub fn add_page_files(&mut self, files: &[(String, String)]) {
        for (name, content) in files {
            self.page_files
                .insert(name.clone(), Kept::new(content, true));
        }
    }

    /// The text of a file a page handed the module ([`Self::add_page_files`]).
    #[must_use]
    pub fn page_file(&self, filename: &str) -> Option<&str> {
        self.page_files.get(filename).map(|k| &*k.text)
    }

    /// The text of an in-memory source registered by [`Self::parse_string`], or `None` for a
    /// file that lives on disk.
    #[must_use]
    pub fn virtual_source(&self, filename: &str) -> Option<&str> {
        self.virtual_files.get(filename).map(|k| &*k.text)
    }

    pub fn switch(&mut self, filename: &str) {
        // A source this parse has read already, one registered by `parse_string` (its name is
        // not an openable path), or one the page handed the module.
        if let Some(kept) = self.kept(filename) {
            self.lines = kept.read_from(0);
            self.restart(filename);
            return;
        }
        let Ok(bytes) = crate::file_access::read(filename) else {
            // Mistyping the path is one of the commonest FIRST things anyone does
            // (`loft examples/helo.loft`), so answer it the way a mistyped
            // function or type is answered: name the file and offer the nearest
            // sibling.  The old text — `Unknown file:<path>`, no space, no
            // suggestion — made a one-character slip look like a broken install.
            let msg = suggest_sibling_file(filename).map_or_else(
                || format!("no such file: {filename}"),
                |s| format!("no such file: {filename} — did you mean '{s}'?"),
            );
            self.diagnostics.add(Level::Fatal, &msg);
            return;
        };
        // A file that is not UTF-8 keeps the line reader it always had, which reports the
        // offending line through the lexer rather than failing the open.
        let content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(e) => {
                let reader = std::io::BufRead::lines(std::io::Cursor::new(e.into_bytes()));
                self.lines = Box::new(reader);
                self.restart(filename);
                return;
            }
        };
        let kept = Kept::new(&content, true);
        self.lines = kept.read_from(0);
        self.parse_snapshot.insert(filename.to_string(), kept);
        self.restart(filename);
    }

    /// Exchange the files two lexers have read, and those a page handed the module.
    pub fn swap_read_files(&mut self, other: &mut Lexer) {
        std::mem::swap(&mut self.parse_snapshot, &mut other.parse_snapshot);
        std::mem::swap(&mut self.page_files, &mut other.page_files);
    }

    /// The kept source `switch` and [`Self::resume_at`] read for `filename`.
    fn kept(&self, filename: &str) -> Option<&Kept> {
        self.virtual_files
            .get(filename)
            .or_else(|| self.page_files.get(filename))
            .or_else(|| self.parse_snapshot.get(filename))
    }

    /// The text this parse read for `filename` — an in-memory source, or the snapshot the
    /// first `switch` to it took — or `None` when this parse has not read it.  Anything that
    /// scans a source's TEXT next to the parse (the auto-`use` pre-scan) asks this first, so
    /// it reads the bytes the parse parsed rather than the disk at a later moment.
    #[must_use]
    pub fn source_text(&self, filename: &str) -> Option<&str> {
        self.virtual_files
            .get(filename)
            .or_else(|| self.parse_snapshot.get(filename))
            .map(|k| &*k.text)
    }

    /// The text of the source line `pos` stands on, as this parse read it — the line the scan
    /// cursor is in, or that line of a source this parse kept — or `None` when the lexer
    /// cannot name it.  For a reader whose grammar is the source's own CHARACTERS rather
    /// than loft's tokens: a type's own format spec (`{dt:%Y-%m}`, `{m:0.00}`), which the
    /// tokens would respell (`0.00` is the number `0`).  A replayed token's cursor is not the
    /// scan cursor, so there the kept source answers.
    /// `@PLN251` O1 — move the read cursor to `at`, the start of an item in a source this
    /// lexer has read whole (`switch` keeps it), so a body is walked in mention order rather
    /// than where the sequential read reaches it.  What is buffered for a look-ahead is
    /// dropped, so no link may be open, and the mode is code: an item starts at the top
    /// level.  `false`, the cursor unmoved, when the source is not kept or a link is open.
    pub fn resume_at(&mut self, at: Position) -> bool {
        if self.links.get() != 0 {
            return false;
        }
        let Some(kept) = self.kept(at.file.as_str()) else {
            return false;
        };
        let lines = kept.lines();
        let skip = (at.line as usize).saturating_sub(1).min(lines.len());
        let offset = lines.get(skip).map_or_else(
            || lines.last().map_or(0, |l| l.offset + (l.till - l.from) + 1),
            |l| l.offset,
        );
        let rest = kept.read_from(skip);
        self.lines = rest;
        self.position = Position {
            file: at.file,
            line: skip as u32,
            pos: 0,
        };
        self.seek_return = None;
        self.prev_end = self.position;
        self.peek = LexResult {
            has: LexItem::None,
            position: self.position,
        };
        self.memory.clear();
        self.replay_return = None;
        self.link = 0;
        self.iter = LineCursor::default();
        self.line_at = offset;
        self.next_line_at = offset;
        self.mode = Mode::Code;
        self.in_format_expr = false;
        self.open_strings.clear();
        self.backtick_strip.clear();
        if let Some(Ok(line)) = self.lines.next() {
            self.enter_line(line);
            self.position.line += 1;
            self.position.pos = 1;
            while self.position.pos < at.pos && self.iter.peek().is_some() {
                self.next_char();
            }
        }
        self.cont();
        true
    }

    #[must_use]
    pub fn source_line(&self, pos: &Position) -> Option<&str> {
        if self.replay_return.is_none()
            && self.position.file == pos.file
            && self.position.line == pos.line
        {
            return Some(&self.iter.line);
        }
        let name = pos.file.as_str();
        let text = &self.kept(name)?.text;
        text.split('\n').nth((pos.line as usize).checked_sub(1)?)
    }

    /// Start a new parse: forget the bytes the previous one read, so this one reads the disk
    /// as it is NOW, once per file, for both its passes.  See `parse_snapshot`.
    pub fn begin_parse(&mut self) {
        self.parse_snapshot.clear();
    }

    /// The length and the content hash ([`content_stamp`]) of each file this parse read, by the
    /// name it was read under: what the parse saw, whatever the file holds by now.
    #[must_use]
    pub fn read_files(&self) -> std::collections::HashMap<String, (u64, u64)> {
        self.parse_snapshot
            .iter()
            .map(|(name, kept)| (name.clone(), content_stamp(kept.text.as_bytes())))
            .collect()
    }

    fn restart(&mut self, filename: &str) {
        self.position = Position {
            file: intern_file(filename),
            line: 0,
            pos: 0,
        };
        // A pending reporting seek belongs to the file being left: restoring it after
        // the switch would stamp the OLD file's line onto the new one's first token.
        self.seek_return = None;
        // Likewise the consumed-source position: `report_pos` also checks the file, so
        // this is the second of two independent guards rather than the only one.
        self.prev_end = self.position;
        self.peek = LexResult {
            has: LexItem::None,
            position: self.position,
        };
        self.memory.clear();
        self.replay_return = None;
        self.link = 0;
        self.links = Rc::new(Cell::new(0));
        self.iter = LineCursor::default();
        self.line_at = 0;
        self.next_line_at = 0;
        self.mode = Mode::Code;
        self.cont();
    }

    fn err(&mut self, level: Level, error: &str) {
        diagnostic!(self, level, "{error}");
        self.diagnostics.note_scanned();
    }

    /// Like [`err`], but carries a stable diagnostic `code` (@PLN102 arc-E E1).
    fn err_coded(&mut self, level: Level, code: &'static str, error: &str) {
        diagnostic!(self, level, code = code, "{error}");
        self.diagnostics.note_scanned();
    }

    /// A literal `}` where a format string expects a hole to close.
    ///
    /// The four string scanners (plain, nested, and the two backtick forms) all reach this
    /// same conclusion, and @PLN131 gives it a fix — so it gets ONE home rather than four
    /// copies that can drift apart in either half.  The rewrite is fully determined by the
    /// code: a literal brace is spelled `}}` and nothing else, which is what makes it the
    /// one fix here that is `Mechanical` with a real `edit`.
    fn unescaped_brace(&mut self) {
        self.err_coded(
            Level::Error,
            "format-unescaped-brace",
            "a literal `}` in a format string — `}` closes an interpolation hole, and none is open",
        );
        // The scanners all consume the `}` before reporting, so the diagnostic sits ONE
        // column past it and the brace to replace is at `col - 1`. Placeable because that
        // offset is a property of this code path rather than of the input — which is what
        // makes this the one fix an applier can run unattended today (@PLN131 step 4).
        let (line, col) = (self.position.line, self.position.pos);
        self.fix_last(Fix {
            kind: FixKind::Mechanical,
            title: "double the brace".to_string(),
            condition: None,
            edit: Some(crate::diagnostics::Edit {
                line,
                col: col.saturating_sub(1).max(1),
                len: 1,
                text: "}}".to_string(),
            }),
            concept: "interpolation",
            concept_ref: "@F35",
        });
    }

    /// A literal `{` where a format string expects a hole to open.
    ///
    /// The mirror of [`unescaped_brace`](Self::unescaped_brace), and it earns the same
    /// shape: one home for four scanners, one code, one mechanical fix.  Until it
    /// existed the two halves of the same mistake got very different answers — `}` a
    /// coded error naming `}}`, `{` a bare "Formatter error" raised four diagnostics
    /// later by a parser that could not know a `{` started it.
    /// An empty `{}` where a format string expects a hole: `@FR-F-Interp` says a hole holds an
    /// expression, and an empty one is almost always a literal pair of braces.  The scanner
    /// stands on the `}` (consumed after the call), one column past the `{`.
    fn empty_hole(&mut self) {
        let mut at = self.position;
        at.pos = at.pos.saturating_sub(1).max(1);
        diagnostic_at!(
            self,
            &at,
            Level::Error,
            "an empty `{{}}` in a text is a format hole with nothing in it — write `{{{{}}}}` for a \
             literal pair of braces, or put the value to show between them"
        );
    }

    fn unclosed_hole(&mut self) {
        // The scanners consume the brace before reporting, so the cursor sits ONE column
        // past the `{`.  Point the caret AT it instead of one past: the whole message is
        // about that character, and a reader following the caret to the space beside it
        // has to guess which of the two the compiler meant.
        let mut at = self.position;
        at.pos = at.pos.saturating_sub(1).max(1);
        diagnostic_at!(
            self,
            &at,
            Level::Error,
            code = "format-unclosed-hole",
            "a literal `{{` in a format string — `{{` opens an interpolation hole, and nothing closes it"
        );
        self.fix_last(Fix {
            kind: FixKind::Mechanical,
            title: "double the brace".to_string(),
            condition: None,
            edit: Some(crate::diagnostics::Edit {
                line: at.line,
                col: at.pos,
                len: 1,
                text: "{{".to_string(),
            }),
            concept: "interpolation",
            concept_ref: "@F35",
        });
    }

    /// Can the hole opened by the `{` just consumed still close on this line?
    ///
    /// A hole holds CODE, and the code scanner stops at the end of a line — so a hole
    /// that does not close on the line it opened never closes at all (`"a {` + newline
    /// is an error today, in a backtick literal as much as a quoted one).  That bound
    /// is what turns a same-line scan into a DECISION rather than a guess, and it is
    /// the whole reason the caller may speak: without it the missing `}` surfaces
    /// several diagnostics later, at a position that says nothing about the `{`.
    ///
    /// Answers `true` — stay silent — for the one thing it does not model, a `//`
    /// comment.  The direction is the point.  A wrong `false` would refuse a legal
    /// program; a wrong `true` only leaves the hole for the parser to report.
    fn hole_closes_on_this_line(&self) -> bool {
        /// What the scan is inside.  A hole nested in a string literal pushes `Code`
        /// again, which is why this is a stack and not a flag.
        #[derive(Clone, Copy, PartialEq)]
        enum Ctx {
            Code,
            Str,
            Backtick,
            Char,
        }
        // The `{` is already consumed, so the hole itself is the first frame.
        let mut stack = vec![Ctx::Code];
        let mut it = self.iter.rest();
        while let Some(c) = it.next() {
            // An escape hides whatever follows it.  That is also what makes the
            // Rust-macro spelling `{\"inner\"}` scan clean: both delimiters are
            // hidden, so the hole sees only the identifier between them.
            if c == '\\' {
                it.next();
                continue;
            }
            match stack.last().copied().unwrap_or(Ctx::Code) {
                Ctx::Code => match c {
                    // The rest of the line is a comment, so nothing on it can close the
                    // hole — but that is a shape nobody writes, and reporting it would
                    // spend the risk budget on a case that does not occur.
                    '/' if it.peek() == Some(&'/') => return true,
                    '{' => stack.push(Ctx::Code),
                    '}' => {
                        stack.pop();
                        if stack.is_empty() {
                            return true;
                        }
                    }
                    '"' => stack.push(Ctx::Str),
                    // A `` ` `` inside a hole can only OPEN a literal: code has no bare
                    // closing backtick.  If that literal runs past the end of the line
                    // the hole cannot close on it either, and running past the line is
                    // exactly what the enclosing literal's own terminator looks like
                    // from in here — both readings are an unclosed hole.
                    '`' => stack.push(Ctx::Backtick),
                    '\'' => stack.push(Ctx::Char),
                    _ => {}
                },
                Ctx::Str | Ctx::Backtick => match c {
                    '"' if stack.last() == Some(&Ctx::Str) => {
                        stack.pop();
                    }
                    '`' if stack.last() == Some(&Ctx::Backtick) => {
                        stack.pop();
                    }
                    '{' | '}' if it.peek() == Some(&c) => {
                        it.next();
                    }
                    '{' => stack.push(Ctx::Code),
                    _ => {}
                },
                Ctx::Char => {
                    if c == '\'' {
                        stack.pop();
                    }
                }
            }
        }
        false
    }

    /// Debug feature to check the amount of currently in use links
    pub fn count_links(&self) -> u32 {
        self.links.get()
    }

    /// Return the currently found lexer element.
    /// The next token, borrowed.  A caller that needs it after moving the lexer on clones
    /// it (`peek().clone()`), and only then: the parser asks this far more often than it
    /// keeps the answer (@PLN166).
    pub fn peek(&self) -> &LexResult {
        &self.peek
    }

    pub fn peek_token(&self, token: &str) -> bool {
        // Compared in place: an operator parse asks this six to eight times per operator,
        // and building a `String` to compare against was 684 206 allocations on a compile
        // of the 12 826-line front-end corpus (@PLN166 B4).
        matches!(&self.peek.has, LexItem::Token(t) if *t == token)
    }

    /// The byte length of the token [`peek`](Self::peek) answers as the source spells it,
    /// when it was written plainly — see [`plain`](Self#structfield.plain) — and `None` for
    /// every other token.
    #[must_use]
    pub fn peek_plain(&self) -> Option<usize> {
        self.plain.map(|len| len as usize)
    }

    /// Byte offset, in the text this lexer reads, of the place the token
    /// [`peek`](Self::peek) answers was read at: where its `position` stands (for a
    /// `"…"` literal, its first content byte).  Meaningful for a token read from the
    /// source of a text handed over whole; a look-ahead's replay has none.
    #[must_use]
    pub fn peek_offset(&self) -> usize {
        self.token_at
    }

    fn end(&mut self) {
        self.peek = LexResult {
            has: LexItem::None,
            position: self.position,
        }
    }

    /// Continue the lexer to the next step.
    /// `@PLN251` H2 (design.md § Mention order): what a token adds to the mention set of the
    /// body or header it stands in — a name; an operator symbol, `as` or `for`, which reach an
    /// `operator` form without naming it; `"` for a string literal, which reaches a format
    /// target's `lit` and `hole_<kind>`.
    #[must_use]
    pub fn mention_of(item: &LexItem) -> Option<&str> {
        match item {
            LexItem::Identifier(name) => Some(name),
            LexItem::Token(t) if MENTION_TOKENS.contains(t) => Some(t),
            LexItem::CString(_) => Some("\""),
            _ => None,
        }
    }

    pub fn cont(&mut self) {
        // Are we at the live edge (scanning fresh) rather than replaying the memory
        // buffer?  Capture it BEFORE the scan, because the scan bumps `self.link` when
        // it replays — so testing `link == memory.len()` afterwards cannot tell a
        // freshly-scanned token (append it to the buffer) apart from a replay of the
        // LAST buffered token (already in the buffer).  Conflating them re-appended a
        // duplicate, so two look-aheads that start at the same position desynced the
        // real parse (guard `link_revert_repeatable_same_region`).
        let at_edge = self.link == self.memory.len();
        if let Some(mentions) = self.mentions.as_mut()
            && let Some(name) = Self::mention_of(&self.peek.has)
            && !mentions.contains(name)
        {
            mentions.insert(name.to_string());
        }
        match &self.peek.has {
            LexItem::Token(t) => {
                if (*t == "(" && self.after_name) || *t == "{" {
                    self.call_forms += 1;
                }
                self.after_name = *t == ")" || *t == "]";
            }
            LexItem::Identifier(_) => self.after_name = true,
            _ => self.after_name = false,
        }
        // Where the source the parser has consumed stops, captured before the cursor
        // runs on to the next token — see `report_pos`.
        self.prev_end = self.position;
        if !self.scan() {
            self.end();
            return;
        }
        // Remember a token freshly scanned at the edge.  A replay (`at_edge` was false)
        // is already in the buffer and must not be appended twice — two look-aheads
        // starting at the same position desynced the real parse when it was
        // (`link_revert_repeatable_same_region`).
        if at_edge && self.link == self.memory.len() {
            if self.count_links() > 0 {
                let read = self.recorded(&self.peek);
                self.memory.push(read);
                self.link += 1;
            } else if !self.memory.is_empty() {
                self.memory.clear();
                self.link = 0;
            }
        } else if at_edge && self.link < self.memory.len() {
            // A mid-scan QUEUE: reading `1..` or `n.v.0.0`, the number lexer emits two
            // tokens from one scan — it pushes the follow-up (`..` / `.`) into the buffer
            // and leaves the NUMBER as the live token.  So the number is the one token
            // the buffer does not hold, and a revert to any point before it replays the
            // follow-up alone: `i + 1..` came back as `i`, `+`, `..`, and the `+` was left
            // with one operand (loft#1164).
            //
            // Insert it BEFORE the queued token and step over it, which leaves the live
            // sequence unchanged — the next `cont()` still replays the follow-up — and
            // makes the buffer say what was actually read.  Whether or not a link is open:
            // a link taken ON the number reads its position from this record, and without
            // it a revert resumed after the follow-up (`x: 2..=5` came back as `= 5`).
            let read = self.recorded(&self.peek);
            self.memory.insert(self.link, read);
            self.link += 1;
        }
    }

    /// Record a link to the current lexer position for [`Self::revert`].
    pub fn link(&mut self) -> Link {
        self.links.set(self.links.get() + 1);
        if self.memory.is_empty() {
            self.memory.push(self.recorded(&self.peek));
            self.link += 1;
        }
        Link {
            links: Rc::clone(&self.links),
            pos: self.link - 1,
        }
    }

    /// The name of the function a `fn name(` here defines and where its `(`
    /// stands, with nothing read; `None` for any other `fn`.
    pub fn nested_fn_name(&mut self) -> Option<(String, Position)> {
        let link = self.link();
        self.cont();
        let name = match &self.peek.has {
            LexItem::Identifier(name) => Some(name.clone()),
            _ => None,
        };
        self.cont();
        let open = self.peek.position;
        let is_fn = self.peek_token("(");
        self.revert(link);
        name.filter(|_| is_fn).map(|name| (name, open))
    }

    /// Where the `(` stands of the `name = fn (` here, with nothing read; `None` for anything else.
    /// Tokens read again after [`Self::nested_fn_as_bind`] are served as the bind it made.
    pub fn fn_bind_open(&mut self) -> Option<Position> {
        if !matches!(self.peek.has, LexItem::Identifier(_)) {
            return None;
        }
        let link = self.link();
        self.cont();
        let mut found = self.peek_token("=");
        self.cont();
        found = found && self.peek_token("fn");
        self.cont();
        let open = self.peek.position;
        found = found && self.peek_token("(");
        self.revert(link);
        found.then_some(open)
    }

    /// Read the `fn name(` here ([`Self::nested_fn_name`]) as the bind it means: the tokens served
    /// next are `target = fn (`.
    pub fn nested_fn_as_bind(&mut self, target: &str) {
        let link = self.link();
        let at = link.pos;
        self.cont();
        self.cont();
        if at + 2 <= self.memory.len() {
            let mut named = self.memory[at + 1].clone();
            let mut bind = named.clone();
            bind.res.has = LexItem::Token("=");
            let mut lambda = named.clone();
            lambda.res.has = LexItem::Token("fn");
            named.res.has = LexItem::Identifier(target.to_string());
            self.memory.splice(at..at + 2, [named, bind, lambda]);
        }
        self.revert(link);
    }

    /// Serve `name = &record.field;` for each of `binds` behind the `{` here, ahead of what the
    /// block holds.
    pub fn links_ahead(&mut self, binds: &[[String; 3]]) {
        let link = self.link();
        let at = link.pos;
        self.cont();
        if let Some(open) = self.memory.get(at).cloned() {
            let mut ahead = Vec::new();
            for [name, record, field] in binds {
                ahead.extend(
                    [
                        LexItem::Identifier(name.clone()),
                        LexItem::Token("="),
                        LexItem::Token("&"),
                        LexItem::Identifier(record.clone()),
                        LexItem::Token("."),
                        LexItem::Identifier(field.clone()),
                        LexItem::Token(";"),
                    ]
                    .into_iter()
                    .map(|has| {
                        let mut token = open.clone();
                        token.res.has = has;
                        token
                    }),
                );
            }
            let behind = at + 1;
            self.memory.splice(behind..behind, ahead);
        }
        self.revert(link);
    }

    /// Rewind the token stream to `link`.
    pub fn revert(&mut self, link: Link) {
        lex_trace(format_args!(
            "revert link {} -> {} (cursor {}:{})",
            self.link, link.pos, self.position.line, self.position.pos
        ));
        self.link = link.pos;
        drop(link);
        self.cont();
    }

    /// Go back to `open`, which stands on a group's opening bracket, with that bracket and the
    /// closing one at `close` taken out: the tokens served next are the group's own.
    pub fn revert_without_group(&mut self, open: Link, close: Link) {
        self.memory.remove(close.pos);
        self.memory.remove(open.pos);
        drop(close);
        self.revert(open);
    }

    pub fn token(&mut self, token: &'static str) -> bool {
        if self.has_token(token) {
            true
        } else {
            diagnostic!(self, Level::Error, "Expect token {token}");
            false
        }
    }

    /// L1: skip tokens until one of `targets` is reached (or end-of-input).
    /// Nested `{...}`, `(...)`, `[...]` are matched and skipped as units so
    /// that a target inside a nested group does not incorrectly terminate
    /// recovery.  The target token itself is NOT consumed — the caller may
    /// decide whether to consume it or treat it as the recovered boundary.
    ///
    /// Use after a failed `token()` call in contexts where the parser would
    /// otherwise produce a cascade of confusing diagnostics.  Returns `true`
    /// if a target was found, `false` on EOF.
    ///
    /// Example: after `Expect token )` in a function-argument list, call
    /// `recover_to(&[")", "{", ";"])` to jump to the nearest plausible
    /// resynchronisation point.
    pub fn recover_to(&mut self, targets: &[&str]) -> bool {
        let mut depth: i32 = 0;
        let mut bc_throttle: u32 = 0;
        loop {
            // Refresh the parse timeout breadcrumb every 256 iterations so a hang in
            // this recovery loop reports its stuck location without paying the mutex
            // check on every token.
            bc_throttle = bc_throttle.wrapping_add(1);
            if bc_throttle.is_multiple_of(256) {
                crate::timeout::checkpoint_parse(
                    self.peek.position.file.as_str(),
                    self.peek.position.line,
                );
            }
            if matches!(self.peek.has, LexItem::None) {
                return false;
            }
            if depth == 0 {
                for t in targets {
                    if self.peek_token(t) {
                        return true;
                    }
                }
            }
            if self.peek_token("{") || self.peek_token("(") || self.peek_token("[") {
                depth += 1;
            } else if self.peek_token("}") || self.peek_token(")") || self.peek_token("]") {
                if depth == 0 {
                    // An unmatched closer at the outer level is also a
                    // valid resynchronisation point — do not consume it.
                    return false;
                }
                depth -= 1;
            }
            self.cont();
        }
    }

    /// Is the parenthesised group just opened a TUPLE literal — does a top-level `,`
    /// reach the caller before the group's own `)`?
    ///
    /// The caller needs the answer BEFORE it parses member 0, which is the only member
    /// parsed before a `,` has proved anything: a tuple MEMBER is not the enclosing
    /// assignment's whole value, so it must not adopt that assignment's destination
    /// variable as its build accumulator the way a parenthesised expression legitimately
    /// does.
    ///
    /// Two things stop the walk short of the closer, and both answer `false`:
    ///
    /// * a depth-0 `;`, or end of input — inside parentheses that means the source is
    ///   malformed, and stopping keeps the scan STATEMENT-LOCAL.  That bound is not only
    ///   about speed: [`revert`](Self::revert) restores the token STREAM and not the
    ///   reporting cursor (a replayed token deliberately leaves `position` where the scan
    ///   reached), so however far this walks is how far a diagnostic raised inside the
    ///   replayed region has its caret pushed.  Unbounded, an unclosed `(` moved its caret
    ///   from the offending line to the end of the function.
    /// * a string literal, stopped BEFORE it is consumed.  A string may carry an
    ///   interpolation HOLE, and the scanner's hole state (`in_format_expr`,
    ///   `open_strings`, the backtick dedent stack) is not part of what a revert restores —
    ///   crossing one and rewinding would leave the lexer's string state out of sync with
    ///   the token stream so the enclosing group fails to close.  Conceding `false` here
    ///   costs nothing for text members (which do not adopt the destination), and only
    ///   misses a tuple whose first element is a vector literal starting with an
    ///   interpolated string.
    ///
    /// Deliberately not [`recover_to`](Self::recover_to), whose depth walk this otherwise
    /// mirrors: recovery is allowed to cross a string, and this is not.
    /// Does the expression about to be read start `name ??` — a default for that name?  The
    /// lexer is restored either way.
    pub fn peek_coalesce_of(&mut self, name: &str) -> bool {
        if !matches!(&self.peek.has, LexItem::Identifier(n) if n == name) {
            return false;
        }
        let saved = self.link();
        self.cont();
        let found = self.peek_token("??");
        self.revert(saved);
        found
    }

    pub fn peek_tuple_literal(&mut self) -> bool {
        let saved = self.link();
        let mut depth: i32 = 0;
        let mut found = false;
        loop {
            if matches!(self.peek.has, LexItem::None | LexItem::CString(_)) {
                break;
            }
            if depth == 0 {
                if self.peek_token(",") {
                    found = true;
                    break;
                }
                if self.peek_token(";") {
                    break;
                }
            }
            if self.peek_token("(") || self.peek_token("[") || self.peek_token("{") {
                depth += 1;
            } else if self.peek_token(")") || self.peek_token("]") || self.peek_token("}") {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            self.cont();
        }
        self.revert(saved);
        found
    }

    /// Is the vector literal whose `[` was just consumed the RECEIVER of a method chain —
    /// is its matching `]` followed by a `.`?  `Some(true)` / `Some(false)` when the scan
    /// reached that `]`, `None` when it stopped first.  The lexer is restored either way.
    ///
    /// The expected type of an argument or a tail belongs to the value the whole
    /// expression produces, and a literal followed by `.map(…)` is not that value: seeding
    /// it made `h([1, 2].map(|x| { "n{x}" }))` into a `vector<text>` refuse its integers.
    ///
    /// It stops, like [`peek_tuple_literal`](Self::peek_tuple_literal), BEFORE a string
    /// literal (an interpolation hole's scanner state is not part of what a revert restores)
    /// and at a `;` outside any group.
    pub fn peek_literal_receiver(&mut self) -> Option<bool> {
        let saved = self.link();
        let mut depth: i32 = 0;
        let mut found = None;
        loop {
            if matches!(self.peek.has, LexItem::None | LexItem::CString(_)) {
                break;
            }
            if depth == 0 && self.peek_token(";") {
                break;
            }
            if self.peek_token("(") || self.peek_token("[") || self.peek_token("{") {
                depth += 1;
            } else if self.peek_token(")") || self.peek_token("]") || self.peek_token("}") {
                if depth == 0 {
                    if self.peek_token("]") {
                        self.cont();
                        found = Some(self.peek_token("."));
                    }
                    break;
                }
                depth -= 1;
            }
            self.cont();
        }
        self.revert(saved);
        found
    }

    /// Is the vector literal whose `[` was just consumed SUBSCRIPTED — is its matching `]`
    /// followed by a `[` — and is that subscript a slice (a `..` at its own depth)?  `None`
    /// when the scan stopped before the literal's `]`.  The lexer is restored either way.
    ///
    /// A subscripted literal is not the value an assignment's destination receives, so it
    /// must not be built INTO that destination (loft#1923): `s = [1][1..1]` sliced the
    /// destination into itself.  Asked before the literal is parsed, so both passes make
    /// the same decision.
    ///
    /// A string element is stepped over when it closed without a hole — the scanner is then
    /// back in code, as before it — and the scan stops at a string that OPENED a hole, whose
    /// scanner state a revert does not restore ([`peek_literal_receiver`](Self::peek_literal_receiver)
    /// stops at every string).
    pub fn peek_literal_subscript(&mut self) -> Option<LiteralSubscript> {
        let saved = self.link();
        let mut depth: i32 = 0;
        let mut found = None;
        loop {
            if matches!(self.peek.has, LexItem::None)
                || (matches!(self.peek.has, LexItem::CString(_)) && self.mode != Mode::Code)
            {
                break;
            }
            if depth == 0 && self.peek_token(";") {
                break;
            }
            if self.peek_token("(") || self.peek_token("[") || self.peek_token("{") {
                depth += 1;
            } else if self.peek_token(")") || self.peek_token("]") || self.peek_token("}") {
                if depth == 0 {
                    if self.peek_token("]") {
                        self.cont();
                        found = Some(if self.peek_token("[") {
                            self.cont();
                            self.subscript_kind()
                        } else if self.peek_token(".") {
                            LiteralSubscript::Receiver
                        } else {
                            while self.peek_token(")") {
                                self.cont();
                            }
                            if ["==", "!=", "<", "<=", ">", ">="]
                                .iter()
                                .any(|op| self.peek_token(op))
                            {
                                LiteralSubscript::Compared
                            } else {
                                LiteralSubscript::None
                            }
                        });
                    }
                    break;
                }
                depth -= 1;
            }
            self.cont();
        }
        self.revert(saved);
        found
    }

    /// Does a `+` follow the closing `]` that comes next, past the parentheses the literal stands
    /// in?  The lexer is restored.
    pub fn peek_chain_of_lists(&mut self) -> bool {
        let saved = self.link();
        let mut found = false;
        if self.has_token("]") {
            while self.peek_token(")") {
                self.cont();
            }
            found = self.peek_token("+");
        }
        self.revert(saved);
        found
    }

    /// Is the closing `]` that comes next followed by a `+` chain with an operand that is a
    /// call given something (`[7] + f(b)`, `[7] + [b.count()]`)?  Such an operand may read,
    /// through what it is given, the place the chain is assigned to; a call through a function
    /// value (`is_value` its name, or a `)`) may through what the closure captured.  A string
    /// that opens a hole stops the scan, whose answer is then yes.  The lexer is restored.
    pub fn peek_chain_gives_to_a_call(&mut self, is_value: impl Fn(&str) -> bool) -> bool {
        let saved = self.link();
        let mut depth: i32 = 0;
        let mut found = false;
        if self.has_token("]") && self.peek_token("+") {
            // What a `(` would call: a name (`is_value` its answer) or a parenthesised value.
            let mut callee = false;
            // The call reaches a record without being given one here.
            let mut reaches = false;
            let mut after_dot = false;
            loop {
                if matches!(self.peek.has, LexItem::None) || (depth == 0 && self.peek_token(";")) {
                    break;
                }
                if matches!(self.peek.has, LexItem::CString(_)) && self.mode != Mode::Code {
                    found = true;
                    break;
                }
                if self.peek_token("(") {
                    self.cont();
                    if callee && (reaches || !self.peek_token(")")) {
                        found = true;
                        break;
                    }
                    callee = false;
                    depth += 1;
                    continue;
                }
                if let LexItem::Identifier(name) = &self.peek.has {
                    callee = true;
                    reaches = after_dot || is_value(name);
                } else {
                    callee = self.peek_token(")");
                    reaches = callee;
                }
                after_dot = self.peek_token(".");
                if self.peek_token("[") || self.peek_token("{") {
                    depth += 1;
                } else if self.peek_token(")") || self.peek_token("]") || self.peek_token("}") {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                self.cont();
            }
        }
        self.revert(saved);
        found
    }

    /// The kind of the subscript whose `[` was just consumed, by a `..` at its own depth; a
    /// scan stopped first (a hole-opening string) cannot say.  Part of
    /// [`peek_literal_subscript`](Self::peek_literal_subscript), which restores the lexer.
    fn subscript_kind(&mut self) -> LiteralSubscript {
        let mut depth: i32 = 0;
        loop {
            if matches!(self.peek.has, LexItem::None)
                || (matches!(self.peek.has, LexItem::CString(_)) && self.mode != Mode::Code)
            {
                return LiteralSubscript::Unknown;
            }
            if depth == 0 && self.peek_token("..") {
                return LiteralSubscript::Slice;
            }
            if self.peek_token("(") || self.peek_token("[") || self.peek_token("{") {
                depth += 1;
            } else if self.peek_token(")") || self.peek_token("]") || self.peek_token("}") {
                if depth == 0 {
                    return LiteralSubscript::Index;
                }
                depth -= 1;
            }
            self.cont();
        }
    }

    /// Shorthand test if the current element is a specific token and skip it if found.
    pub fn has_token(&mut self, token: &'static str) -> bool {
        if self.peek_token(token) {
            self.cont();
            true
        } else {
            false
        }
    }

    /// Like `has_token(">")` but also splits `>>` into `>` + `>` so that
    /// nested generic types like `vector<vector<T>>` parse correctly.
    pub fn has_closing_angle(&mut self) -> bool {
        if self.peek_token(">") {
            self.cont();
            true
        } else if let LexItem::Token(t) = self.peek.has
            && t.starts_with('>')
            && t.len() > 1
        {
            self.peek.has = LexItem::Token(&t[1..]);
            true
        } else {
            false
        }
    }

    /// Expect a closing `>` for generic types.  Like `token(">")` but handles
    /// `>>` splitting for nested generics.
    pub fn closing_angle(&mut self) -> bool {
        if self.has_closing_angle() {
            true
        } else {
            diagnostic!(self, Level::Error, "Expect token >");
            false
        }
    }

    /// Shorthand test if the current element is a specific local keyword, so not one of the reserved
    pub fn has_keyword(&mut self, keyword: &'static str) -> bool {
        // Compared in place, as `peek_token` does: a `String` built to compare against was
        // one allocation per keyword test (`-> const T` asks one per declared result).
        if matches!(&self.peek.has, LexItem::Identifier(n) if n == keyword) {
            self.cont();
            true
        } else {
            false
        }
    }

    /// Shorthand test if the current element is a number and skip it if found.
    pub fn has_integer(&mut self) -> Option<u32> {
        if let LexItem::Integer(n, _) = self.peek.has {
            self.cont();
            Some(n)
        } else {
            None
        }
    }

    /// Shorthand test if the current element is a number and skip it if found.
    pub fn has_long(&mut self) -> Option<u64> {
        if let LexItem::Long(n) = self.peek.has {
            self.cont();
            Some(n)
        } else if let LexItem::Integer(n, _zero) = self.peek.has {
            self.cont();
            Some(u64::from(n))
        } else {
            None
        }
    }

    pub fn has_char(&mut self) -> Option<u32> {
        if let LexItem::Character(c) = self.peek.has {
            self.cont();
            Some(c)
        } else {
            None
        }
    }

    /// Shorthand test if the current element is a constant string and skip it if found.
    pub fn has_cstring(&mut self) -> Option<String> {
        if let LexItem::CString(n) = &mut self.peek.has {
            // Taken, not copied: the token is replaced by the next one here, and a link
            // that can return to it holds its own record of it.
            let n = std::mem::take(n);
            self.cont();
            Some(n)
        } else {
            None
        }
    }

    /// Shorthand test if the current element is a float and skip it if found.
    pub fn has_float(&mut self) -> Option<f64> {
        if let LexItem::Float(n, _) = self.peek.has {
            self.cont();
            Some(n)
        } else {
            None
        }
    }

    /// An `l`-suffixed integer literal (`123l`), skipped if found.
    pub fn has_wide(&mut self) -> Option<u64> {
        if let LexItem::Wide(n) = self.peek.has {
            self.cont();
            Some(n)
        } else {
            None
        }
    }

    /// A `d`-suffixed decimal literal (`2.5d`), skipped if found.
    pub fn has_double(&mut self) -> Option<f64> {
        if let LexItem::Double(n) = self.peek.has {
            self.cont();
            Some(n)
        } else {
            None
        }
    }

    /// Shorthand test if the current element is a float and skip it if found.
    pub fn has_single(&mut self) -> Option<f32> {
        if let LexItem::Single(n) = self.peek.has {
            self.cont();
            Some(n)
        } else {
            None
        }
    }

    // @F17 — named-argument detection (two-token lookahead)
    /// Peek two tokens ahead to detect `identifier :` (named argument syntax).
    /// Returns `Some(name)` if the pattern matches, without consuming any tokens.
    /// Returns `None` if the current token is not an identifier followed by `:`.
    /// Is the next token a `)` that a `(` follows — the close of a parenthesised callee,
    /// `(c.cb)()`?  Nothing is consumed.
    pub fn peek_call_after_close(&mut self) -> bool {
        if !self.peek_token(")") {
            return false;
        }
        let saved = self.link();
        self.cont();
        let call = self.peek_token("(");
        self.revert(saved);
        call
    }

    pub fn peek_named_arg(&mut self) -> Option<String> {
        if let LexItem::Identifier(ref name) = self.peek.has {
            let name = name.clone();
            let saved = self.link();
            self.cont(); // consume identifier
            let is_colon = self.peek_token(":");
            let is_double_colon = self.peek_token("::");
            self.revert(saved); // restore to before identifier
            if is_colon && !is_double_colon {
                return Some(name);
            }
        }
        None
    }

    /// Shorthand test if the current element is an identifier and skip it if found.
    /// A pattern's wildcard `_`, consumed when it is next.  `_` lexes as an identifier, so
    /// `has_token("_")` never sees it.
    pub fn has_wildcard(&mut self) -> bool {
        if matches!(&self.peek().has, LexItem::Identifier(id) if id == "_") {
            self.cont();
            true
        } else {
            false
        }
    }

    pub fn has_identifier(&mut self) -> Option<String> {
        if let LexItem::Identifier(n) = &self.peek.has {
            let n = n.clone();
            self.name_pos = self.peek.position;
            self.cont();
            Some(n)
        } else {
            None
        }
    }

    /// Consume an identifier and return it together with its start position.
    /// Diagnostics about the named entity (an unknown type / variable) must
    /// point here; after consumption the cursor drifts to the next token.
    pub fn has_identifier_pos(&mut self) -> Option<(String, Position)> {
        if let LexItem::Identifier(n) = &self.peek.has {
            let n = n.clone();
            let pos = self.peek.position;
            lex_trace(format_args!(
                "idpos {n:?} @ {}:{} (cursor {}:{})",
                pos.line, pos.pos, self.position.line, self.position.pos
            ));
            self.cont();
            Some((n, pos))
        } else {
            None
        }
    }

    /// Create a lexer from a static string
    #[allow(unused)]
    pub fn from_str(s: &str, filename: &str) -> Lexer {
        Self::from_str_with(s, filename, LexConfig::default())
    }

    /// Like [`from_str`](Self::from_str) but with an explicit lexicon, so the SAME
    /// lexer tokenises a non-loft surface syntax (e.g. `loft.toml`).  The lexicon
    /// is set BEFORE the first token is primed, so it applies from the first char.
    pub fn from_str_with(s: &str, filename: &str, config: LexConfig) -> Lexer {
        let mut v = Vec::new();
        for l in s.split('\n') {
            v.push(Ok(String::from(l)));
        }
        let mut res = Lexer::new_with(v.into_iter(), filename, config);
        res.cont();
        res
    }
}

/// The ASCII halves of a token set: the token each character is on its own, and which
/// characters begin a two-character token.  A character outside ASCII is asked of the set itself.
fn token_tables(tokens: &HashSet<&'static str>) -> ([Option<&'static str>; 128], [bool; 128]) {
    let mut one = [None; 128];
    let mut two = [false; 128];
    for &t in tokens {
        let mut cs = t.chars();
        let (Some(a), second, None) = (cs.next(), cs.next(), cs.next()) else {
            continue;
        };
        if a.is_ascii() {
            if second.is_some() {
                two[a as usize] = true;
            } else {
                one[a as usize] = Some(t);
            }
        }
    }
    (one, two)
}

#[cfg(test)]
mod test {
    fn test_id(lexer: &Lexer, id: &str) {
        assert_eq!(lexer.peek().has, LexItem::Identifier(String::from(id)));
    }

    fn links(lexer: &Lexer, nr: u32) {
        assert_eq!(lexer.count_links(), nr);
    }

    fn array(lexer: &mut Lexer) -> Vec<LexItem> {
        let mut rest = Vec::new();
        rest.push(lexer.peek().has.clone());
        while lexer.scan() {
            rest.push(lexer.peek().has.clone());
        }
        rest
    }

    use super::*;

    /// loft#1648 — both passes of ONE parse read a file's bytes once, and the next parse
    /// reads the disk again, keeping pass 1 and pass 2 on identical source text even if an
    /// external writer updates the file mid-compile.
    #[test]
    fn one_parse_reads_a_file_once_and_the_next_parse_reads_it_again() {
        let path = std::env::temp_dir().join(format!("loft_1648_{}.loft", std::process::id()));
        let path_s = path.to_string_lossy().to_string();
        crate::file_access::write(&path, "first_pass_text").unwrap();
        let mut lexer = Lexer::default();
        lexer.begin_parse();
        lexer.switch(&path_s);
        test_id(&lexer, "first_pass_text");
        // Rewritten between the two passes, as a concurrent extraction would.
        crate::file_access::write(&path, "second_pass_text").unwrap();
        lexer.switch(&path_s);
        test_id(&lexer, "first_pass_text");
        // A new parse sees the disk as it is now.
        lexer.begin_parse();
        lexer.switch(&path_s);
        test_id(&lexer, "second_pass_text");
        let _ = crate::file_access::remove_file(&path);
    }

    /// A kept source answers the lines its split gives, from every line on, each at the offset
    /// that counts one byte for every line end before it: tabs, `\r\n`, a lone `\r`, a multi-line
    /// string, empty lines, and a last line with and without its newline.
    #[test]
    fn a_kept_source_reads_the_lines_of_its_split() {
        let texts = [
            "",
            "\n",
            "a",
            "a\n",
            "a\n\n\n",
            "\ta\u{20ac}\r\n\r\n\tb\r\n",
            "a\r\nb\nc\r",
            "s = `\n    one\n\ttwo\n  `;\nt",
        ];
        for text in texts {
            for as_file in [true, false] {
                let split: Vec<&str> = if as_file {
                    text.lines().collect()
                } else {
                    text.split('\n').collect()
                };
                let kept = Kept::new(text, as_file);
                for skip in 0..=split.len() {
                    let read: Vec<String> =
                        kept.read_from(skip).map(|l| l.expect("a line")).collect();
                    assert_eq!(read, split[skip..], "{text:?} from line {skip}");
                    if let Some(line) = kept.lines().get(skip) {
                        let before: usize = split[..skip].iter().map(|l| l.len() + 1).sum();
                        assert_eq!(line.offset, before, "{text:?} line {skip}");
                    }
                }
            }
        }
    }

    /// `@PLN251` O1 — a read resumed at an item gives the tokens, positions included, the
    /// sequential read gave from that item on: over every `fn` of `default/` and `lib/`.
    #[test]
    fn a_read_resumed_at_a_function_reads_what_the_sequential_read_did() {
        let root = env!("CARGO_MANIFEST_DIR");
        let mut files: Vec<String> = Vec::new();
        let libs = crate::file_access::read_dir(format!("{root}/lib")).unwrap_or_default();
        for dir in std::iter::once(format!("{root}/default"))
            .chain(libs.iter().map(|e| format!("{}/src", e.native())))
        {
            for entry in crate::file_access::read_dir(&dir).unwrap_or_default() {
                if crate::file_access::extension(&entry).as_deref() == Some("loft") {
                    files.push(entry.native());
                }
            }
        }
        files.sort();
        assert!(files.len() > 10, "the corpus was found: {}", files.len());
        let mut resumed = 0;
        for path in &files {
            let mut lexer = Lexer::default();
            lexer.begin_parse();
            lexer.switch(path);
            // A bare scan does not drive the format-string modes as the parser does, so it
            // can drift out of code mode; an item is compared only where it read in code.
            let top = |l: &Lexer| l.mode == Mode::Code && l.open_strings.is_empty();
            let mut seq: Vec<LexResult> = vec![lexer.peek().clone()];
            let mut at_top: Vec<bool> = vec![top(&lexer)];
            while lexer.scan() {
                seq.push(lexer.peek().clone());
                at_top.push(top(&lexer));
            }
            for (i, tok) in seq.iter().enumerate() {
                if tok.has != LexItem::Token("fn") || !at_top[i] || tok.position.pos != 1 {
                    continue;
                }
                assert!(
                    lexer.resume_at(tok.position),
                    "{path}: resume at {:?}",
                    tok.position
                );
                let mut got: Vec<LexResult> = vec![lexer.peek().clone()];
                while got.len() < 40 && lexer.scan() {
                    got.push(lexer.peek().clone());
                }
                let want = &seq[i..(i + got.len()).min(seq.len())];
                assert_eq!(
                    got.as_slice(),
                    want,
                    "{path}: resumed at {:?}",
                    tok.position
                );
                resumed += 1;
            }
        }
        assert!(resumed > 100, "functions resumed at: {resumed}");
    }

    fn validate(s: &'static str, data: &[LexItem]) {
        let res = array(&mut Lexer::from_str(s, "validate"));
        assert_eq!(res, data);
    }

    /// Lex a single `"…"` literal in JSON mode ([`LexConfig::json`]) and return the
    /// decoded [`LexItem::CString`] content.
    #[cfg(test)]
    fn json_str(s: &str) -> String {
        let l = Lexer::from_str_with(s, "json", LexConfig::json());
        match l.peek().has.clone() {
            LexItem::CString(c) => c,
            other => panic!("expected CString, got {other:?}"),
        }
    }

    /// Lex a single `"…"` literal in normal loft mode and return the decoded string.
    #[cfg(test)]
    fn loft_str(s: &str) -> String {
        let l = Lexer::from_str(s, "loft");
        match l.peek().has.clone() {
            LexItem::CString(c) => c,
            other => panic!("expected CString, got {other:?}"),
        }
    }

    /// The first [`LexItem`] of `s` lexed in JSON mode.
    #[cfg(test)]
    fn json_first(s: &str) -> LexItem {
        Lexer::from_str_with(s, "json", LexConfig::json())
            .peek()
            .has
            .clone()
    }

    /// A comment is not a token: the scan steps over it, however many lines of it there
    /// are, and the token before it stays the one a number asks about.
    #[test]
    fn a_comment_is_stepped_over_where_it_is_scanned() {
        // `x.` then a comment, then `0.5`: still the field `0` of `x`, then `.5`.
        validate_cont(
            "x. // note\n0.5 // tail\n// a whole line\ny",
            &[
                LexItem::Identifier("x".to_string()),
                LexItem::Token("."),
                LexItem::Integer(0, true),
                LexItem::Token("."),
                LexItem::Integer(5, false),
                LexItem::Identifier("y".to_string()),
            ],
        );
        // Fifty thousand comment lines are fifty thousand steps of one loop.
        let long = "// c\n".repeat(50_000) + "z";
        let l = Lexer::from_str(&long, "long");
        assert_eq!(l.peek().has, LexItem::Identifier("z".to_string()));
        assert_eq!(l.peek().position.line, 50_001);
        // A lexicon's own marker, and a lexicon without one.
        let cfg = Lexer::from_str_with("a # b c\nd", "cfg", LexConfig::config(&["="], "#"));
        assert_eq!(cfg.peek().has, LexItem::Identifier("a".to_string()));
        let mut cfg = cfg;
        cfg.cont();
        assert_eq!(cfg.peek().has, LexItem::Identifier("d".to_string()));
    }

    /// [`Lexer::peek_offset`] is where the token stands in the text, in BYTES: after a
    /// multi-byte character, on a later line, and for a literal at its first content byte.
    #[test]
    fn a_token_reports_the_byte_it_was_read_at() {
        // `{` 0 · `"é"` 1-4, content at 2 · `:` 5 · `12` 7 · `,` 9 · line 2 starts at 11 ·
        // `"k"` 13-15, content at 14 · `:` 17 · `true` 18 · `}` 22.
        let mut l = Lexer::from_str_with("{\"é\": 12,\n  \"k\" :true}", "json", LexConfig::json());
        let mut read = Vec::new();
        while l.peek().has != LexItem::None {
            read.push((l.peek().has.clone(), l.peek_offset()));
            l.cont();
        }
        assert_eq!(
            read,
            vec![
                (LexItem::Token("{"), 0),
                (LexItem::CString("é".to_string()), 2),
                (LexItem::Token(":"), 5),
                (LexItem::Integer(12, false), 7),
                (LexItem::Token(","), 9),
                (LexItem::CString("k".to_string()), 14),
                (LexItem::Token(":"), 17),
                (LexItem::Identifier("true".to_string()), 18),
                (LexItem::Token("}"), 22),
            ]
        );
    }

    /// [`Lexer::peek_plain`] answers a token's source length exactly when the source spells
    /// it plainly, and nothing for any other spelling — the JSON reader takes a plain
    /// token's value without reading the source again, so a wrong `Some` is a wrong parse.
    #[test]
    fn a_plainly_written_token_reports_its_source_length() {
        let json = |s: &str| Lexer::from_str_with(s, "json", LexConfig::json()).peek_plain();
        // Decimal digits alone, leading zeros counted: the length is the source's.
        assert_eq!(json("42"), Some(2));
        assert_eq!(json("0"), Some(1));
        assert_eq!(json("007"), Some(3));
        assert_eq!(json("42,"), Some(2));
        assert_eq!(json("9223372036854775807"), Some(19));
        for other in [
            "9223372036854775808",
            "1.5",
            "1e5",
            "1E5",
            "1_000",
            "0x1f",
            "0b11",
            "12abc",
            "1..2",
            "5.x",
        ] {
            assert_eq!(json(other), None, "{other}");
        }
        // A literal of plain text: the bytes of its content.
        assert_eq!(json("\"abc\""), Some(3));
        assert_eq!(json("\"\""), Some(0));
        assert_eq!(json("\"é{}\" ,"), Some(4));
        for other in [
            "\"a\\nb\"",
            "\"a\\\\\"",
            "\"a\tb\"",
            "\"a\rb\"",
            "\"abc",
            "abc",
            "[",
            "-",
            "",
        ] {
            assert_eq!(json(other), None, "{other:?}");
        }
        // In loft a brace is not plain text: it opens a hole or stands for one brace.
        let loft = |s: &str| Lexer::from_str(s, "loft").peek_plain();
        assert_eq!(loft("\"abc\""), Some(3));
        assert_eq!(loft("\"a{b}c\""), None);
        assert_eq!(loft("\"a{{b\""), None);
        assert_eq!(loft("\"a}}b\""), None);
        // The next token replaces the answer.
        let mut two = Lexer::from_str_with("42 [", "json", LexConfig::json());
        assert_eq!(two.peek_plain(), Some(2));
        two.cont();
        assert_eq!(two.peek_plain(), None);
    }

    /// A literal is read in runs of plain text with whatever interrupts them in between,
    /// and the position after it counts characters, not bytes.
    #[test]
    fn a_string_read_in_runs_is_the_string_read_by_character() {
        assert_eq!(json_str("\"plain\""), "plain");
        assert_eq!(json_str("\"a\\nb\\tc\""), "a\nb\tc");
        assert_eq!(json_str("\"é\\u00e9é{x}}\""), "ééé{x}}");
        assert_eq!(json_str("\"a\tb\""), "a\tb");
        assert_eq!(loft_str("\"a{{b}}c\""), "a{b}c");
        let mut l = Lexer::from_str_with("\"é中\" 7", "json", LexConfig::json());
        l.cont();
        assert_eq!(l.peek().has, LexItem::Integer(7, false));
        // `"é中" 7`: the quote, two characters, the quote, a space — the `7` is sixth.
        assert_eq!(l.peek().position.pos, 6);
    }

    /// @PLN109 Phase 1c — loft's lexer already distinguishes integer-shaped from
    /// fractional numbers (the basis for Phase 2's `Parsed::Int` vs
    /// `Parsed::Number` mapping).  Load-bearing for H5: a 16-digit integer must
    /// reach the parser as an exact `Long(u64)`, NOT rounded through f64.
    #[test]
    fn json_number_classification() {
        assert_eq!(json_first("42"), LexItem::Integer(42, false));
        // H5: 2^53 + 1 preserved exactly as Long — the whole point of the arc.
        assert_eq!(
            json_first("9007199254740993"),
            LexItem::Long(9_007_199_254_740_993)
        );
        assert!(matches!(json_first("3.14"), LexItem::Float(..)));
        // Exponent-bearing numbers are Float (1b): `1e3` / `1E5` are not i64.
        assert!(matches!(json_first("1e3"), LexItem::Float(..)));
        assert!(matches!(json_first("1E5"), LexItem::Float(..)));
    }

    /// @PLN109 Phase 1a — JSON string escapes decode in JSON mode: `\/` and
    /// `\uXXXX` (four hex, no braces) with surrogate-pair combining.  The `\\uXXXX`
    /// in each Rust literal is the two chars backslash-u reaching the lexer (the
    /// JSON source text); the expected side is the decoded scalar.
    #[test]
    fn json_string_escapes() {
        assert_eq!(json_str("\"a\\/b\""), "a/b"); // \/ -> /
        assert_eq!(json_str("\"\\u0041\""), "A"); // A -> A
        assert_eq!(json_str("\"\\u00e9\""), "é"); // é -> é
        assert_eq!(json_str("\"\\u2764\""), "❤"); // ❤ -> ❤ (BMP)
        assert_eq!(json_str("\"\\uD83D\\uDE00\""), "😀"); // surrogate pair -> U+1F600
        assert_eq!(json_str("\"\\uD834\\uDD1E\""), "𝄞"); // astral pair -> U+1D11E
        assert_eq!(json_str("\"a\\u0041b\\/c\""), "aAb/c"); // mixed in one string
        // loft's own escapes still work in JSON mode (lenient superset).
        assert_eq!(json_str("\"x\\ty\""), "x\ty");
    }

    /// @PLN109 Phase 1a — normal loft string lexing is UNCHANGED: `\u{…}` braces
    /// form still decodes, `\t` still works, and the JSON-only escapes are NOT
    /// silently accepted (they still route to loft's error path, not `/` / a char).
    #[test]
    fn loft_string_escapes_unchanged() {
        assert_eq!(loft_str("\"\\u{41}\""), "A"); // braces form still works
        assert_eq!(loft_str("\"a\\tb\""), "a\tb"); // \t
        // `\/` and `\uXXXX` are NOT decoded in loft mode — bare `\u` and unknown
        // `\/` route to the error path (emit `?`), so they do NOT decode.
        assert_ne!(loft_str("\"a\\/b\""), "a/b");
        assert_ne!(loft_str("\"\\u0041\""), "A");
    }

    #[cfg(test)]
    fn error(s: &'static str, err: &'static str) {
        let mut l = Lexer::from_str(s, "error");
        l.cont();
        assert_eq!(format!("{:?}", l.diagnostics), err.to_string());
    }

    #[cfg(test)]
    fn tokens(s: &'static str, t: &'static [&'static str]) {
        let mut data: Vec<LexItem> = Vec::new();
        for s in t {
            if s.chars().next().unwrap().is_ascii_digit() {
                if let Ok(res) = s.parse::<u32>() {
                    data.push(LexItem::Integer(res, false));
                } else {
                    panic!("Cannot parse {s}");
                }
            } else if KEYWORDS.contains(s) || TOKENS.contains(s) {
                data.push(LexItem::Token(s));
            } else {
                data.push(LexItem::Identifier((*s).to_string()));
            }
        }
        assert_eq!(array(&mut Lexer::from_str(s, "tokens")), data);
    }

    #[test]
    fn stray_unrecognized_char_errors_and_advances() {
        // #434 — an unrecognized character (such as a stray '\' in code) must emit
        // an error and advance past the character rather than looping on the same position.
        let mut l = Lexer::from_str("5 \\ 2", "stray");
        // Drain with a hard cap well above the ~4 real tokens: if the lexer fails to
        // advance, the stream never reaches `None` and only the cap stops it — that
        // overrun IS the bug this guards against.
        let mut steps = 0;
        while l.peek().has != LexItem::None && steps < 50 {
            l.cont();
            steps += 1;
        }
        assert!(
            steps < 50,
            "lexer did not advance past a stray '\\' — it hangs"
        );
        assert!(
            format!("{:?}", l.diagnostics).contains("Unexpected character"),
            "a stray '\\' must report an 'Unexpected character' error"
        );
    }

    #[test]
    fn test_lexer() {
        validate("1234", &[LexItem::Integer(1234, false)]);
        validate("0xaf", &[LexItem::Integer(0xaf, false)]);
        validate("1e2", &[LexItem::Float(100.0, false)]);
        validate(
            "1..4",
            &[
                LexItem::Integer(1, false),
                LexItem::Token(".."),
                LexItem::Integer(4, false),
            ],
        );
        tokens("=1+2", &["=", "1", "+", "2"]);
        tokens("=if 1 in a", &["=", "if", "1", "in", "a"]);
    }

    /// Drive the lexer through `cont()` (the API the parser uses) so
    /// `self.peek` stays current for context-dependent rules like
    /// P195's "previous token was `.`".  The plain `array()` helper
    /// calls `next()` directly and leaves `peek` stale, which is fine
    /// for whitespace-insensitive tokens but not for context-aware
    /// ones.
    fn cont_array(lexer: &mut Lexer) -> Vec<LexItem> {
        let mut rest = Vec::new();
        while !matches!(lexer.peek().has, LexItem::None) {
            rest.push(lexer.peek().has.clone());
            lexer.cont();
        }
        rest
    }

    fn validate_cont(s: &'static str, data: &[LexItem]) {
        let mut lex = Lexer::from_str(s, "validate_cont");
        let res = cont_array(&mut lex);
        assert_eq!(res, data);
    }

    /// P195: when the previous token is `.` (field access), a digit
    /// followed by `.<digit>` must lex as integer + `.` + integer
    /// (chained tuple-index access), not as a single float literal.
    #[test]
    fn p195_chained_tuple_index_does_not_glue_into_float() {
        // n.v.0.0 — the inner `0.0` is two tuple indices, not a float.
        validate_cont(
            "n.v.0.0",
            &[
                LexItem::Identifier("n".to_string()),
                LexItem::Token("."),
                LexItem::Identifier("v".to_string()),
                LexItem::Token("."),
                LexItem::Integer(0, true),
                LexItem::Token("."),
                LexItem::Integer(0, true),
            ],
        );
        // Stand-alone float still works at expression position.
        validate_cont("0.0", &[LexItem::Float(0.0, true)]);
        validate_cont(
            "x = 0.0",
            &[
                LexItem::Identifier("x".to_string()),
                LexItem::Token("="),
                LexItem::Float(0.0, true),
            ],
        );
        // Mixed: float at expression position, integer after `.`.
        validate_cont(
            "1.5 + p.0",
            &[
                LexItem::Float(1.5, false),
                LexItem::Token("+"),
                LexItem::Identifier("p".to_string()),
                LexItem::Token("."),
                LexItem::Integer(0, true),
            ],
        );
        // Non-leading-zero too: `t.1.2.3`.
        validate_cont(
            "t.1.2.3",
            &[
                LexItem::Identifier("t".to_string()),
                LexItem::Token("."),
                LexItem::Integer(1, false),
                LexItem::Token("."),
                LexItem::Integer(2, false),
                LexItem::Token("."),
                LexItem::Integer(3, false),
            ],
        );
        // Range still wins over field access: `0..5` is range, not
        // tuple index `.5`.
        validate_cont(
            "0..5",
            &[
                LexItem::Integer(0, true),
                LexItem::Token(".."),
                LexItem::Integer(5, false),
            ],
        );
    }

    /// P234: when the previous token is `.`, an integer followed by
    /// `.<ident>` must lex as integer + `.` + ident (struct field
    /// access through a tuple element), not as a malformed float.
    /// Pre-fix the lexer raised "Problem parsing float" because `0.x`
    /// matched the float-fraction grammar then failed at the
    /// non-digit `x`.  P195 already handled the digit-after case
    /// (`0.0`); P234 extends it to the identifier-after case (`0.x`).
    #[test]
    fn p234_tuple_index_then_field_does_not_glue_into_float() {
        // r.0.x — `r` ident, `.` field, `0` tuple index, `.` field, `x` ident.
        validate_cont(
            "r.0.x",
            &[
                LexItem::Identifier("r".to_string()),
                LexItem::Token("."),
                LexItem::Integer(0, true),
                LexItem::Token("."),
                LexItem::Identifier("x".to_string()),
            ],
        );
        // p.1.field — non-leading-zero too.
        validate_cont(
            "p.1.field",
            &[
                LexItem::Identifier("p".to_string()),
                LexItem::Token("."),
                LexItem::Integer(1, false),
                LexItem::Token("."),
                LexItem::Identifier("field".to_string()),
            ],
        );
    }

    /// A letter or `_` after an integer's dot starts a method or a field, never a float
    /// fraction: `5.tri()` calls `tri` on `5`, as `(5).tri()` does.
    #[test]
    fn integer_then_member_does_not_glue_into_float() {
        validate_cont(
            "123.a",
            &[
                LexItem::Integer(123, false),
                LexItem::Token("."),
                LexItem::Identifier("a".to_string()),
            ],
        );
        validate_cont(
            "5._x",
            &[
                LexItem::Integer(5, false),
                LexItem::Token("."),
                LexItem::Identifier("_x".to_string()),
            ],
        );
    }

    #[test]
    fn lexer_errors() {
        error("12. ", "[\"Error: Problem parsing float at error:1:4\"]");
        // An `e` with no digit after it is no exponent: the letters are a suffix, refused as one.
        error(
            "1.12ea",
            "[\"Error: `ea` is not a numeric suffix; write `f` for a `single` literal (`1.5f`) or `d` for a `float` (`1.5d`) — a bare decimal literal is a `float`, and a `single` in a `#width 32` file at error:1:7\"]",
        );
        error(
            "123456789012345678901",
            "[\"Error: Problem parsing number at error:1:22\"]",
        );
        error(
            "\"1\\a2\"",
            "[\"Error: Unknown escape sequence at error:1:4\"]",
        );
        error(
            "\"\\",
            "[\"Fatal: String not correctly terminated at error:1:3\"]",
        );
        error(
            "\"1\\t2",
            "[\"Fatal: String not correctly terminated at error:1:6\"]",
        );
        error(
            "\"12\nss",
            "[\"Fatal: String not correctly terminated at error:1:4\"]",
        );
    }

    #[test]
    fn test_links() {
        let mut lex = Lexer::from_str("{num:1 + a*(2.0e2+= b )", "test_links");
        assert_eq!(lex.count_links(), 0);
        assert_eq!(lex.peek().has, LexItem::Token("{"));
        {
            lex.cont();
            test_id(&lex, "num");
            let l1 = lex.link();
            links(&lex, 1);
            test_id(&lex, "num");
            lex.cont();
            assert!(lex.has_token(":"));
            assert_eq!(lex.peek().has, LexItem::Integer(1, false));
            links(&lex, 1);
            lex.revert(l1);
            test_id(&lex, "num");
            links(&lex, 0);
        }
        links(&lex, 0);
        test_id(&lex, "num");
        lex.cont();
        links(&lex, 0);
        assert_eq!(lex.peek().has, LexItem::Token(":"));
        lex.mode = Mode::Code;
        assert!(lex.has_token(":"));
        if let Some(n) = lex.has_integer() {
            assert_eq!(n, 1);
        } else {
            panic!("Expected a number")
        }
        assert!(lex.has_token("+"));
        if let Some(n) = lex.has_identifier() {
            assert_eq!(n, "a");
        } else {
            panic!("Expected an identifier")
        }
        assert!(lex.has_token("*"));
        assert!(lex.has_token("("));
        if let LexResult {
            has: LexItem::Float(f, _),
            ..
        } = lex.peek()
        {
            assert!(f64::abs(f - 200.0) < 0.00001);
        } else {
            panic!("Expected a float")
        }
        lex.cont();
        assert!(lex.has_token("+="));
    }

    #[test]
    fn link_revert_replays_a_queued_number_split() {
        // A number that ends at a `..` or a field `.` emits TWO tokens from one scan: the
        // lexer returns the NUMBER and queues the follow-up in the replay buffer.  Both
        // must survive a revert, or an expression re-read after a look-ahead loses its
        // operand — `(s[i + 1..])` came back as `i`, `+`, `..` and left the `+` with one
        // side (loft#1164).
        let mut lex = Lexer::from_str("i + 1..4", "queued_split");
        assert_eq!(lex.peek().has, LexItem::Identifier("i".into()));

        // Look ahead over the whole expression, the way a tuple-literal classifier does.
        let l = lex.link();
        for _ in 0..5 {
            lex.cont();
        }
        lex.revert(l);

        // The replay must be what was READ, number included.
        assert_eq!(lex.peek().has, LexItem::Identifier("i".into()));
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Token("+"));
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Integer(1, false));
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Token(".."));
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Integer(4, false));
    }

    #[test]
    fn link_taken_on_a_number_before_a_range_replays_the_number() {
        // A number read before `..` queues the `..` and returns the number live.  With no
        // link open the buffer then held the `..` alone, so a link taken ON the number had no
        // record of it: a revert replayed from after the `..` and the parser met `= 5`
        // (`x: 2..=5` in a match arm, behind a peek that read nothing).
        let mut lex = Lexer::from_str("x 2..=5", "link_on_queued_number");
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Integer(2, false));
        let l = lex.link();
        assert!(lex.has_identifier().is_none());
        lex.revert(l);
        assert_eq!(lex.peek().has, LexItem::Integer(2, false));
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Token(".."));
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Token("="));
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Integer(5, false));
    }

    #[test]
    fn a_queued_follow_up_sits_where_its_text_starts() {
        // The `..` or `.` queued after a number is a token of its own and sits at its own
        // first character, never at the number's or the next token's: a scan that steps token
        // by token reads an unchanged position as no progress (loft#2679).
        for (src, want) in [
            ("0..n", vec![1, 2, 4]),
            ("12..=3", vec![1, 3, 5, 6]),
            ("t.0.1", vec![1, 2, 3, 4, 5]),
            ("5.abs", vec![1, 2, 3]),
        ] {
            let mut lex = Lexer::from_str(src, "queued_position");
            let mut got = Vec::new();
            while !matches!(lex.peek().has, LexItem::None) {
                got.push(lex.peek().position.pos);
                lex.cont();
            }
            assert_eq!(got, want, "{src}");
        }
    }

    #[test]
    fn link_revert_repeatable_same_region() {
        // @PLN35 — two SEQUENTIAL link/revert look-aheads that start at the SAME
        // position (the shape `peek_named_arg` + a second classifier peek make) must
        // leave the stream intact.  The replay buffer must NOT duplicate the last
        // token replayed by the second peek: `cont()` decided whether to remember a
        // token from `link == memory.len()` AFTER `next()`, but `next()` bumps `link`
        // when it replays, so replaying the last buffered token fired the same branch
        // and re-appended a copy — the real parse then read that token twice.
        let mut lex = Lexer::from_str("a b c d", "link_repeat");
        assert_eq!(lex.peek().has, LexItem::Identifier("a".into()));

        // Peek 1: buffer through `b`, then revert to `a`.
        let l1 = lex.link();
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Identifier("b".into()));
        lex.revert(l1);
        assert_eq!(lex.peek().has, LexItem::Identifier("a".into()));

        // Peek 2: SAME start — replay `b` (the last buffered token), then revert.
        let l2 = lex.link();
        lex.cont();
        assert_eq!(lex.peek().has, LexItem::Identifier("b".into()));
        lex.revert(l2);
        assert_eq!(lex.peek().has, LexItem::Identifier("a".into()));
        assert_eq!(lex.count_links(), 0);

        // The real parse must now read a, b, c, d — not a, b, b, … (the corruption).
        for id in ["a", "b", "c", "d"] {
            assert_eq!(lex.peek().has, LexItem::Identifier(id.into()));
            lex.cont();
        }
        assert_eq!(lex.peek().has, LexItem::None);
    }

    #[test]
    fn link_revert_nested_links() {
        // Multiple links open at once: an inner link taken while an outer link is
        // still live, reverted inner-then-outer, must restore cleanly and keep the
        // full stream intact.
        let mut lex = Lexer::from_str("a b c d e", "link_nested");
        let outer = lex.link(); // at `a`
        lex.cont(); // b
        let inner = lex.link(); // at `b`
        lex.cont(); // c
        assert_eq!(lex.peek().has, LexItem::Identifier("c".into()));
        assert_eq!(lex.count_links(), 2);
        lex.revert(inner);
        assert_eq!(lex.peek().has, LexItem::Identifier("b".into()));
        assert_eq!(lex.count_links(), 1);
        lex.revert(outer);
        assert_eq!(lex.peek().has, LexItem::Identifier("a".into()));
        assert_eq!(lex.count_links(), 0);
        for id in ["a", "b", "c", "d", "e"] {
            assert_eq!(lex.peek().has, LexItem::Identifier(id.into()));
            lex.cont();
        }
        assert_eq!(lex.peek().has, LexItem::None);
    }

    #[test]
    fn test_formats() {
        validate(
            "\"ab{{cd}}ef\"",
            &[LexItem::CString("ab{cd}ef".to_string())],
        );
        validate(
            "\"ab{c:d}ef\"",
            &[
                LexItem::CString("ab".to_string()),
                LexItem::Identifier("c".to_string()),
                LexItem::Token(":"),
                LexItem::Identifier("d".to_string()),
                LexItem::CString("ef".to_string()),
            ],
        );
    }
}
