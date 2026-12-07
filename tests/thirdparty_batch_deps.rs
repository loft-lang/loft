// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The registry's third-party gate builds a shim against the dependency it is published WITH.
//!
//! The gate builds each `[c] shim` to read what it links, and a shim may include a declared
//! dependency's header as `"<dependency>/<header>.h"`.  `registry-sign.sh` checks each tarball
//! alone, so a dependency published in the same run was not beside it: the gate took the
//! newest copy `loft install` had extracted instead.  When `gpu` 0.5.0 changed a callback's
//! colour to `uint32_t`, `gpu_gl` 0.3.7 — written for that header — failed to build against
//! the installed 0.4.3, and the whole run went unsigned.  The signing run now lays its batch
//! out one directory per name and hands it to the gate as `THIRDPARTY_BATCH`, which the gate
//! reads before the install cache.
//!
//! The cell: a dependency `dp` whose header declares a `uint32_t` callback, and a package
//! `user` whose shim fills that callback.  With no install cache (an empty `HOME`) the shim
//! cannot find `dp/dp.h` alone, and builds once the batch holds `dp`.

use loft::file_access as fa;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn write(path: &Path, text: &str) {
    fa::create_dir_all(path.parent().expect("a parent")).expect("dir");
    fa::write(path, text).expect("write");
}

fn gate(repo: &Path, home: &Path, batch: Option<&Path>) -> (bool, String) {
    let mut cmd = loft::platform::process::harness_command("python3");
    cmd.arg(repo_root().join("scripts/thirdparty.py"))
        .args(["--gate", "--repo"])
        .arg(repo)
        .env("HOME", home)
        .env_remove("THIRDPARTY_BATCH");
    if let Some(b) = batch {
        cmd.env("THIRDPARTY_BATCH", b);
    }
    let out = cmd.output().expect("python3");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn a_shim_reads_its_dependencys_header_from_the_signing_batch() {
    // exemption (approved by the owner): the gate builds no shim on Windows
    // (`thirdparty.py` `shim_artifact`: a `.so` whose links `readelf`/`otool` read), so there
    // is nothing here to observe.  Windows substitute: none.
    if cfg!(windows) {
        return;
    }
    let dir = std::env::temp_dir().join(format!("loft_tpbatch_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    let home = dir.join("home");
    fa::create_dir_all(&home).expect("home");
    let batch = dir.join("batch");
    write(
        &batch.join("dp/loft.toml"),
        "[package]\nname = \"dp\"\nversion = \"0.5.0\"\n\n[c]\nshim = \"c/dp.c\"\n",
    );
    write(
        &batch.join("dp/c/dp.h"),
        "#include <stdint.h>\ntypedef struct { void (*begin)(int64_t dev, uint32_t colour); } dp_table;\n",
    );
    write(&batch.join("dp/c/dp.c"), "#include \"dp.h\"\n");
    let user = dir.join("user");
    write(
        &user.join("loft.toml"),
        "[package]\nname = \"user\"\nversion = \"0.3.7\"\n\n[dependencies]\ndp = \">=0.5.0\"\n\n[c]\nshim = \"c/user.c\"\n",
    );
    write(
        &user.join("c/user.c"),
        "// Copyright (c) 2026 Jurjen Stellingwerff\n// SPDX-License-Identifier: LGPL-3.0-or-later\n#include \"dp/dp.h\"\nstatic void begin(int64_t dev, uint32_t colour) { (void)dev; (void)colour; }\nconst dp_table user_table = { begin };\n",
    );
    let (alone, said) = gate(&user, &home, None);
    assert!(
        !alone && said.contains("could not be built"),
        "control: with no copy of `dp` anywhere the shim cannot build, so the gate refuses — {said}"
    );
    let (with_batch, said) = gate(&user, &home, Some(&batch));
    assert!(
        with_batch,
        "with `dp` in the signing batch the shim builds against its header — {said}"
    );
    let _ = fa::remove_dir_all(&dir);
}
