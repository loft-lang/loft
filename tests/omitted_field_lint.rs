// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `advice[omitted-field-zero]` names what an omitted field holds (`@FR-D-Rec`, `@FR-D-Enum`).
//!
//! A struct literal that omits a field leaves it its type's default, and the advice says so: a
//! scalar's zero, an enum's variant BY NAME, since which one that is lies in another declaration.
//! An enum with no default refuses the literal outright, and the advice beside that error would
//! say the opposite of what happens.  A notice that must NOT appear is visible to no channel the
//! suite scores, so it is asserted here.
//!
//! Binary-invoked like `tests/group_apart_lint.rs`: end-to-end compile diagnostics on stderr,
//! `LOFT_NO_CACHE` because a warm run skips the re-parse that produces them.

use loft::file_access as fa;
use std::path::PathBuf;

const CODE: &str = "advice[omitted-field-zero]";

fn diagnostics_of(name: &str, src: &str) -> String {
    let dir = std::env::temp_dir().join("loft_omitted_field_lint");
    fa::create_dir_all(&dir).expect("probe dir");
    let path = dir.join(format!("{name}.loft"));
    fa::write(&path, src).expect("write probe");
    let out = loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
        .arg("--interpret")
        .arg(&path)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("spawn loft");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn an_omitted_enum_field_is_advised_with_its_variant() {
    let err = diagnostics_of(
        "enum_variant",
        "enum C { Red, Green }\nenum T { Node { left: T }, Leaf }\nstruct S { c: C, t: T, n: integer }\n\
         fn main() { s = S { n: 1 }; print(\"{s.n}\"); }\n",
    );
    assert!(
        err.contains(CODE) && err.contains("(`c` is `Red`, `t` is `Leaf`)"),
        "the advice names the variant each field holds:\n{err}"
    );
}

#[test]
fn an_omitted_optional_enum_field_is_not_advised() {
    let err = diagnostics_of(
        "enum_optional",
        "enum C { Red, Green }\nstruct S { c: C?, n: integer }\n\
         fn main() { s = S { n: 1 }; print(\"{s.n}\"); }\n",
    );
    assert!(!err.contains(CODE), "a null is what its type says:\n{err}");
}

#[test]
fn an_enum_without_a_default_is_refused_without_the_advice() {
    let err = diagnostics_of(
        "enum_endless",
        "enum C { Link { next: C } }\nstruct S { c: C, n: integer }\n\
         fn main() { s = S { n: 1 }; print(\"{s.n}\"); }\n",
    );
    assert!(
        err.contains("field `c: C` is an enum with no default"),
        "the (D-Enum) refusal must fire:\n{err}"
    );
    assert!(
        !err.contains(CODE),
        "the field takes no default — the advice contradicts the refusal:\n{err}"
    );
}

#[test]
fn an_omitted_scalar_field_is_still_advised() {
    // The control: without it the silent cases above are vacuous.
    let err = diagnostics_of(
        "scalar",
        "struct S { hover: integer, palette_pick: integer }\n\
         fn main() { s = S { hover: 3 }; print(\"{s.palette_pick}\"); }\n",
    );
    assert!(
        err.contains(CODE) && err.contains("takes the type's zero"),
        "an omitted scalar field takes its zero:\n{err}"
    );
}
