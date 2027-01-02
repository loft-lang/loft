// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: the files a built target carries (an ESP app, a C page)

//! The files a built program carries with it, found from what names them: an ESP-IDF app's
//! packed assets (`--native-esp`, esp_app.rs) and a page's base filesystem (`--native-c
//! --html`, when the program declares no `[[embed]]`).  One rule for both, so the device and the
//! page carry the same files (TANMATSU.md § A loft program as an app).

use loft::file_access as fa;
use std::path::{Path, PathBuf};

/// Every file under `dir`, as its path relative to `root` with `/` between names, sorted so
/// the packed table is the same on every run.
pub(crate) fn files_under(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    walk_files(root, dir, out);
    // One sort, after the walk: sorting inside the recursion re-sorted the whole list once per
    // directory, minutes for a program beside a large tree.
    out.sort();
}

/// [`files_under`]'s walk, unsorted.
fn walk_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fa::read_dir(dir) else {
        return;
    };
    for e in entries {
        let p = e.os_spelling();
        let name = fa::file_name(&p).unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if fa::is_dir(&p) {
            walk_files(root, &p, out);
        } else if let Ok(rel) = p.strip_prefix(root) {
            let rel: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            out.push((rel.join("/"), p));
        }
    }
}

/// `*` in a pattern matches any run of characters inside one name (never a `/`).
pub(crate) fn glob_match(pattern: &[u8], path: &[u8]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((b'*', rest)) => (0..=path.len())
            .take_while(|&k| k == 0 || path[k - 1] != b'/')
            .any(|k| glob_match(rest, &path[k..])),
        Some((c, rest)) => path
            .split_first()
            .is_some_and(|(p, tail)| p == c && glob_match(rest, tail)),
    }
}

/// The files `assets` names, relative to `program_dir` with `/` between names: a file, a
/// directory (every file under it), or a pattern with `*` (every file it matches); an entry
/// starting with `!` takes what it matches out again.  An entry that matches nothing is refused,
/// so a typing error does not ship an app without its files — except the default `assets`.
///
/// # Errors
/// An entry that names nothing beside the program.
pub(crate) fn asset_files(
    program_dir: &Path,
    assets: &[String],
) -> Result<Vec<(String, PathBuf)>, String> {
    let mut files = Vec::new();
    let mut every = Vec::new();
    files_under(program_dir, program_dir, &mut every);
    let mut drop = Vec::new();
    for a in assets {
        let a = fa::portable_str(a.trim_start_matches("./"));
        if let Some(out) = a.strip_prefix('!') {
            drop.push(out.to_string());
            continue;
        }
        let p = program_dir.join(&a);
        let before = files.len();
        if a.contains('*') {
            files.extend(
                every
                    .iter()
                    .filter(|(rel, _)| glob_match(a.as_bytes(), rel.as_bytes()))
                    .cloned(),
            );
        } else if fa::is_dir(&p) {
            files_under(program_dir, &p, &mut files);
        } else if fa::is_file(&p) {
            files.push((a.clone(), p));
        }
        if files.len() == before && a != "assets" {
            return Err(format!("--assets: `{a}` names no file beside the program"));
        }
    }
    files.retain(|(rel, _)| {
        !drop.iter().any(|d| {
            glob_match(d.as_bytes(), rel.as_bytes())
                || rel.starts_with(&format!("{}/", d.trim_end_matches('/')))
        })
    });
    files.sort();
    files.dedup();
    Ok(files)
}

/// The functions the compiler hands the source place of a call (`loft_lit(cx, "game.loft", 9),
/// INT64_C(4)`), by their names in the C.
fn takes_a_place(function: &str) -> bool {
    function == "loft_assert"
        || function == "loft_panic"
        || function.starts_with("loft_log_")
        || ["n_assert_eq", "n_assert_ne"].iter().any(|n| {
            function
                .strip_suffix(n)
                .is_some_and(|instance| instance.is_empty() || instance.ends_with('_'))
        })
}

/// The text constants the program and its libraries write (@C164), read from the unit `c`: each is a
/// `loft_lit(cx, "…", n)` behind the runtime's own text.  A string of the runtime is none of them, nor is
/// the source file a fault, a log line or an `assert` names.  The texts of its constant tables come last.
pub(crate) fn program_texts(c: &str) -> Vec<String> {
    let c = loft::c::written_for_program(c);
    let mut out = Vec::new();
    let b = c.as_bytes();
    // The function of every call the text stands in, outermost first.
    let mut calls: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = c[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = c[i..].find('\n').map_or(b.len(), |e| i + e);
            }
            b'\'' => {
                // a character literal: skip it, so a `'"'` opens no string
                i += 1;
                while i < b.len() && b[i] != b'\'' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'(' => {
                let from = b[..i]
                    .iter()
                    .rposition(|ch| !(ch.is_ascii_alphanumeric() || *ch == b'_'))
                    .map_or(0, |k| k + 1);
                calls.push(&c[from..i]);
                i += 1;
            }
            b')' => {
                calls.pop();
                i += 1;
            }
            b'"' => {
                let constant = c[..i].ends_with("loft_lit(cx, ");
                let text = c_string_at(b, &mut i);
                let place = calls.len() > 1
                    && takes_a_place(calls[calls.len() - 2])
                    && c[i.min(c.len())..]
                        .split_once(')')
                        .is_some_and(|(_, then)| then.starts_with(", INT64_C("));
                if constant && !place {
                    out.push(text);
                }
            }
            _ => i += 1,
        }
    }
    for part in c.split("uint32_t loft_cwords_").skip(1) {
        let line = part.split('\n').next().unwrap_or_default();
        if let Some((_, words)) = line.split_once("[] = { ") {
            table_texts(words, &mut out);
        }
    }
    out
}

/// The texts of a constant table (`TABLE = ["a.txt", …]`), which the C holds as the `words` of its
/// store: pairs of `u32`, the first pair the store's own.  A record opens with its size in pairs, below
/// zero where it is free, and one that is a text has its length behind that, then its bytes.
fn table_texts(words: &str, out: &mut Vec<String>) {
    let words: Vec<u32> = words
        .split([',', ' ', 'u', '}', ';'])
        .filter_map(|w| w.parse().ok())
        .collect();
    let mut at = 2;
    while let Some(&[size, length]) = words.get(at..at + 2) {
        let size = size.cast_signed();
        let behind = at + 2 * size.unsigned_abs() as usize;
        if behind == at {
            break;
        }
        let length = length as usize;
        let held = words.get(at + 2..behind.min(words.len())).unwrap_or(&[]);
        if size > 0 && length > 0 && length <= 4 * held.len() {
            let bytes = held.iter().flat_map(|w| w.to_le_bytes()).take(length);
            if let Ok(text) = String::from_utf8(bytes.collect())
                && !text.contains('\0')
            {
                out.push(text);
            }
        }
        at = behind;
    }
}

/// The C string that opens at `*i`, as it is at run time (a byte that is no printable ASCII is written as
/// three octal digits); `*i` goes behind it.
fn c_string_at(b: &[u8], i: &mut usize) -> String {
    let mut lit = Vec::new();
    *i += 1;
    while *i < b.len() && b[*i] != b'"' {
        if b[*i] != b'\\' || *i + 1 >= b.len() {
            lit.push(b[*i]);
            *i += 1;
            continue;
        }
        let octal = b
            .get(*i + 1..*i + 4)
            .filter(|d| d.iter().all(|x| (b'0'..=b'7').contains(x)));
        if let Some(d) = octal {
            let value = d.iter().fold(0u32, |v, x| v * 8 + u32::from(x - b'0'));
            lit.push(u8::try_from(value & 255).unwrap_or(0));
            *i += 4;
        } else {
            lit.push(b[*i + 1]);
            *i += 2;
        }
    }
    *i += 1;
    String::from_utf8_lossy(&lit).into_owned()
}

/// The files the `[android]` table of the program in `program_dir` signs with: its keystore, and a file a
/// password is read from.  They stay on the machine that builds.
fn signing_files(program_dir: &Path) -> Vec<PathBuf> {
    let dir = if program_dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        program_dir
    };
    let Some(root) = loft::resolution_scope::project_root_from(dir) else {
        return Vec::new();
    };
    let table = loft::manifest::read_manifest(&root.join("loft.toml").to_string_lossy())
        .map(|m| m.android)
        .unwrap_or_default();
    let password = |v: &Option<String>| {
        v.as_deref()
            .and_then(|v| v.strip_prefix("file:"))
            .map(String::from)
    };
    [
        table.keystore.clone(),
        password(&table.ks_pass),
        password(&table.key_pass),
    ]
    .into_iter()
    .flatten()
    .map(|named| fa::plain_canonical(&root.join(named)))
    .collect()
}

/// Refuse a list of files to pack that holds one the program's app is signed with.
///
/// # Errors
/// The first such file, by its path from the program.
pub(crate) fn refuse_signing_files<'a>(
    program_dir: &Path,
    asked_by: &str,
    files: impl IntoIterator<Item = (&'a str, &'a Path)>,
) -> Result<(), String> {
    let kept = signing_files(program_dir);
    for (rel, path) in files {
        if kept.contains(&fa::plain_canonical(path)) {
            return Err(format!(
                "{asked_by}: `{rel}` cannot be packed: `[android]` in loft.toml names it to sign the app, \
                 and what is packed can be read by everyone who has the app or the page"
            ));
        }
    }
    Ok(())
}

/// Why a file goes into the app: what named it.
pub(crate) type Reason = String;

/// The files an app built from the program in `program_dir` carries, each by its path relative
/// to the program, the file on this machine, and why it is in (@C164): the ones `listed` names
/// (`--assets`), or without a list the ones the program names ([`named_assets`]).  One rule for
/// every target that packs a program's files — the ESP app, the C page and the Android app — so
/// a program finds the same files on each.
///
/// # Errors
/// A listed entry that names nothing beside the program, or a file the app is signed with.
pub(crate) fn carried_files(
    program_dir: &Path,
    c: &str,
    listed: &[String],
) -> Result<Vec<(String, PathBuf, Reason)>, String> {
    if listed.is_empty() {
        return Ok(named_assets(program_dir, c));
    }
    let files = asset_files(program_dir, listed)?;
    refuse_signing_files(
        program_dir,
        "--assets",
        files.iter().map(|(r, p)| (r.as_str(), p.as_path())),
    )?;
    Ok(files
        .into_iter()
        .map(|(r, p)| (r, p, "named by --assets".to_string()))
        .collect())
}

/// The files beside the program that the program can open, found from what names them, never
/// from a list:
///
/// - its path written in the program (a text constant of the unit), or in a file already
///   packed (theme.json naming a sheet), with nothing but a `/` or a quote before it;
/// - a directory and an extension the program writes as constants of their own, which is how
///   a path built at run time leaves them in the C (`"{dir}/levels/{name}.json"` is the
///   constants `/levels/` and `.json`): every file directly in that directory with that
///   extension.
///
/// A file packed for the second reason is read for paths too.  What nothing names stays out.
/// `loft.toml`, `loft.lock` and a loft source go in only where the program itself names them, never because
/// a packed file does; a file the app is signed with ([`signing_files`]) never goes in.
pub(crate) fn named_assets(program_dir: &Path, c: &str) -> Vec<(String, PathBuf, Reason)> {
    let literals = program_texts(c);
    let dirs: Vec<String> = literals
        .iter()
        .filter(|l| l.ends_with('/') && l.len() > 1 && !l.contains(' '))
        .map(|l| l.trim_start_matches("./").trim_matches('/').to_string())
        .filter(|d| !d.is_empty())
        .collect();
    let exts: Vec<&str> = literals
        .iter()
        .map(String::as_str)
        .filter(|l| {
            l.len() > 1
                && l.len() <= 9
                && l.starts_with('.')
                && l[1..].bytes().all(|b| b.is_ascii_alphanumeric())
        })
        .collect();
    let mut every = Vec::new();
    files_under(program_dir, program_dir, &mut every);
    let kept = signing_files(program_dir);
    if !kept.is_empty() {
        every.retain(|(_, path)| !kept.contains(&fa::plain_canonical(path)));
    }
    let of_the_build = |rel: &str| {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        name == "loft.toml"
            || name == "loft.lock"
            || name.rsplit_once('.').is_some_and(|(_, ext)| ext == "loft")
    };
    // A constant of the program names a file by its path relative to the program, or by that
    // path's tail after a directory built at run time (`"{dir}/theme.json"` leaves `/theme.json`).
    // An absolute path (a library's file on the build machine) reaches no packed file on the
    // device, where only relative paths fall through to the assets.
    let program_names = |rel: &str| {
        literals.iter().any(|l| {
            let l = l.strip_prefix("./").unwrap_or(l);
            l == rel || l.strip_prefix('/').is_some_and(|tail| tail == rel)
        })
    };
    // The packed texts a path can be named in, each with its file.
    let mut texts: Vec<(String, String)> = Vec::new();
    let mut chosen: Vec<(String, PathBuf, Reason)> = Vec::new();
    let names = |text: &str, rel: &str| {
        text.match_indices(rel).any(|(at, _)| {
            let before = text[..at].chars().next_back();
            let after = text[at + rel.len()..].chars().next();
            matches!(before, None | Some('/' | '"' | '\'' | '\n'))
                && matches!(after, None | Some('"' | '\'' | '\n'))
        })
    };
    let mut read = 0;
    loop {
        let mut grew = false;
        for (rel, path) in &every {
            if chosen.iter().any(|(r, _, _)| r == rel) {
                continue;
            }
            let reason = program_names(rel)
                .then(|| "named in the program".to_string())
                .or_else(|| {
                    texts[read.min(texts.len())..]
                        .iter()
                        .chain(texts[..read.min(texts.len())].iter())
                        .find(|(t, _)| !of_the_build(rel) && names(t, rel))
                        .map(|(_, from)| format!("named in {from}"))
                })
                .or_else(|| {
                    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel.as_str()));
                    let ext = name.rfind('.').map(|k| &name[k..])?;
                    (dirs.iter().any(|d| d == dir) && exts.contains(&ext))
                        .then(|| format!("in `{dir}/`, a `{ext}` the program builds a path to"))
                });
            if let Some(reason) = reason {
                chosen.push((rel.clone(), path.clone(), reason));
                grew = true;
            }
        }
        read = texts.len();
        // A packed text file can name more files: read each one once.
        for (rel, path, _) in &chosen {
            if texts.iter().any(|(_, from)| from == rel) {
                continue;
            }
            if let Ok(t) = fa::read_to_string(path) {
                if t.len() <= 1 << 20 {
                    texts.push((t, rel.clone()));
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    chosen.sort();
    chosen
}
