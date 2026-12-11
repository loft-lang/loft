// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-F-Std` (C23-R6) — the standard library's private items are not in a program's
//! namespace.  A generated program defines a function under every name the stdlib declares
//! without `pub` that a program can spell (lower case, `@FR-Op-Std`: the `Op…` operator
//! functions are the stdlib's alone), each answering its index, and prints their sum: it
//! compiles and answers on both backends, so the next private helper the stdlib gains cannot
//! land in a program's namespace.
use loft::file_access as fa;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every name a line of `default/*.loft` declares as a function without `pub`, and a program
/// could declare too: lower case (`@FR-Op-Std` refuses any other function name in a program).
fn private_names() -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    let mut files: Vec<PathBuf> = fa::read_dir(root().join("default"))
        .expect("default/")
        .into_iter()
        .map(|entry| entry.os_spelling())
        .filter(|p| fa::extension(p).as_deref() == Some("loft"))
        .collect();
    files.sort();
    for f in files {
        let text = fa::read_to_string(&f).expect("stdlib source");
        for line in text.lines() {
            let Some(rest) = line.strip_prefix("fn ") else {
                continue;
            };
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let after = rest.trim_start()[name.len()..].trim_start();
            let spellable = name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !name.is_empty() && spellable && (after.starts_with('(') || after.starts_with('<')) {
                names.insert(name);
            }
        }
    }
    names.into_iter().collect()
}

#[test]
fn a_program_defines_every_private_stdlib_name() {
    let names = private_names();
    assert!(
        names.len() > 40,
        "found only {} private stdlib functions: the scan no longer reads default/",
        names.len()
    );
    let mut src = String::new();
    for (i, n) in names.iter().enumerate() {
        src.push_str(&format!("fn {n}() -> integer {{ {i} }}\n"));
    }
    src.push_str("fn main() {\n  t = 0;\n");
    for n in &names {
        src.push_str(&format!("  t += {n}();\n"));
    }
    src.push_str("  println(\"{t}\");\n}\n");
    let want = (names.len() * (names.len() - 1) / 2).to_string();
    let tmp = std::env::temp_dir().join(format!("loft_stdlib_namespace_{}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).expect("scratch");
    let program = tmp.join("private_names.loft");
    fa::write(&program, &src).expect("program");
    for mode in ["--interpret", "--native"] {
        let out =
            loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
                .arg(mode)
                .arg(&program)
                .env("LOFT_NO_CACHE", "1")
                .current_dir(&tmp)
                .output()
                .expect("run loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.trim() == want,
            "{mode}: a program defining the {} private stdlib names should print {want}, got \
             {:?}\n{}",
            names.len(),
            stdout.trim(),
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .filter(|l| l.starts_with("error"))
                .take(5)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}
