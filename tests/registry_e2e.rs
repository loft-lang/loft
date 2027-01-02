// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! End-to-end integration test for the PKG.REG file-based registry.
//!
//! Sets up a tiny in-process HTTP fixture server, hosts an
//! `index.json` + a real package tarball produced by
//! `loft::package::package_create`, then exercises the full
//! `loft::install::install_one` pipeline against the fixture URL.
//! Verifies:
//!
//! - the tarball is downloaded byte-for-byte;
//! - sha256 is checked (corruption causes hard failure);
//! - the package extracts to `~/.loft/registry/<pkg>-<v>/`;
//! - `loft.lock` is written with the expected fields;
//! - `extract_tarball` produces a directory tree matching the
//!   original `package_create` input (the missing roundtrip test).
//!
//! Test isolation: each test points `HOME` at a fresh tmpdir so the
//! global cache (`~/.loft/registry`) doesn't leak between tests or
//! collide with the developer's real cache.  The fixture HTTP server
//! binds `127.0.0.1:0` (kernel-picked port) so parallel test runs
//! don't conflict.

#![cfg(feature = "registry")]

use loft::file_access as fa;
use std::collections::HashMap;
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[path = "common/mod.rs"]
mod common;

// ── HTTP fixture server ───────────────────────────────────────────

/// Tiny single-threaded HTTP server.  Serves a static map of
/// `path → bytes`.  Returns 404 on unknown paths.  Shuts down via
/// `Drop` on the handle.  ~120 lines, no external HTTP framework
/// (the project's stdlib is enough for a 1xx-200 mock server).
struct FixtureServer {
    base_url: String,
    shutdown: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    /// Every path requested, in order.
    asked: Arc<Mutex<Vec<String>>>,
}

impl FixtureServer {
    fn new(initial: HashMap<String, Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let local = listener.local_addr().expect("addr");
        let base_url = format!("http://{}", local);
        let shutdown = Arc::new(AtomicBool::new(false));
        let files = Arc::new(Mutex::new(initial));
        let shutdown_clone = Arc::clone(&shutdown);
        let files_clone = Arc::clone(&files);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let asked_clone = Arc::clone(&asked);
        let join = thread::spawn(move || {
            while !shutdown_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // An accepted socket inherits the listener's O_NONBLOCK on macOS and
                        // the BSDs (not on Linux): the handler would read `WouldBlock` before a
                        // slow client's request line arrived, or stop a large `write_all`
                        // half way, and the client saw "Unexpected EOF" under load.
                        stream.set_nonblocking(false).ok();
                        let f = Arc::clone(&files_clone);
                        let asked = Arc::clone(&asked_clone);
                        thread::spawn(move || {
                            let map = f.lock().unwrap().clone();
                            handle_request(stream, &map, &asked);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url,
            shutdown,
            join: Some(join),
            files,
            asked,
        }
    }

    fn url_for(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// A fixture file with these bytes is answered `500`: a request that gets no usable answer,
/// where an unknown path is a `404` the host speaks for.
const SERVER_ERROR: &[u8] = b"<answer 500>";

fn handle_request(
    mut stream: TcpStream,
    files: &HashMap<String, Vec<u8>>,
    asked: &Mutex<Vec<String>>,
) {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string();
    asked.lock().unwrap().push(path.clone());
    // Drain headers.
    let mut hdr = String::new();
    loop {
        hdr.clear();
        if reader.read_line(&mut hdr).is_err() {
            return;
        }
        if hdr == "\r\n" || hdr == "\n" || hdr.is_empty() {
            break;
        }
    }
    let response: Vec<u8> = if files.get(&path).is_some_and(|d| d == SERVER_ERROR) {
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec()
    } else if let Some(data) = files.get(&path) {
        let mut r = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
            data.len()
        )
        .into_bytes();
        r.extend_from_slice(data);
        r
    } else {
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found"
            .to_vec()
    };
    let _ = stream.write_all(&response);
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

// ── Test helpers ──────────────────────────────────────────────────

/// Per-test tmpdir; the test sets `HOME=<tmpdir>` so the install
/// cache lives there instead of the developer's real `~/.loft/`.
fn tmpdir(name: &str) -> PathBuf {
    let mut p = env::temp_dir();
    p.push(format!("loft_e2e_{}_{}", std::process::id(), name));
    if fa::exists(&p) {
        let _ = fa::remove_dir_all(&p);
    }
    fa::create_dir_all(&p).unwrap();
    p
}

/// Run `cmd` where no Rust toolchain can be found: `PATH` cut to the system directories, and
/// rustup's own selection removed.  A test runs under cargo, and cargo started through a rustup
/// proxy hands every child `RUSTUP_TOOLCHAIN` and `RUSTUP_HOME`; with those set, a rustup shim
/// in `/usr/bin` (Ubuntu's `rustup` package puts one there) answers `rustc --version` from any
/// directory, so the `PATH` cut alone hid nothing on such a machine.
fn without_rust_toolchain(cmd: &mut std::process::Command) -> &mut std::process::Command {
    // No compiler to build a library with: no rustc, and no C compiler for a hosted unit
    // (a library is a C unit by default, `@PLN206`; `/usr/bin` holds `cc` on macOS).
    cmd.env("PATH", "/usr/bin:/bin")
        .env("LOFT_CC", "/nonexistent/loft-test-cc")
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("RUSTUP_HOME")
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fa::create_dir_all(parent).unwrap();
    }
    fa::write(path, content).unwrap();
}

/// Build a sample loft package on disk and return its path.
fn make_sample_package(name: &str, version: &str, tmp: &Path) -> PathBuf {
    let pkg = tmp.join("pkg_src");
    write_file(
        &pkg.join("loft.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nloft = \">=0.8\"\n\n[library]\nentry = \"src/{name}.loft\"\n"
        ),
    );
    write_file(
        &pkg.join("src").join(format!("{name}.loft")),
        &format!("// {name} source\npub fn id() -> text {{ return \"{name}-{version}\"; }}\n"),
    );
    write_file(&pkg.join("README.md"), &format!("# {name}\n"));
    pkg
}

/// Atomically swap HOME + LOFT_HOME for the duration of the test.  Returns a
/// guard that restores the previous values on drop.  Tests in this
/// file share a process so we serialise via a Mutex — install
/// resolution reads `registry_index::cache_dir()` once per call so a short
/// window of mutated env is enough.
///
/// @P332: we set `LOFT_HOME` (not just `HOME`), because `cache_dir()` reads
/// `LOFT_HOME` first and `dirs::home_dir()` ignores `$HOME` on Windows.
/// Setting both keeps the isolation cross-platform.
struct HomeGuard {
    prev_home: Option<String>,
    prev_loft_home: Option<String>,
    /// Released once `drop` has put the old values back: a test that takes the lock earlier has
    /// its own `HOME` overwritten.
    _lock: std::sync::MutexGuard<'static, ()>,
}
static HOME_LOCK: Mutex<()> = Mutex::new(());

impl HomeGuard {
    fn set(new_home: &Path) -> Self {
        let lock = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_home = env::var("HOME").ok();
        let prev_loft_home = env::var("LOFT_HOME").ok();
        // SAFETY: env::set_var is documented unsafe in newer Rust due to
        // process-wide effects; we serialise via HOME_LOCK so only one
        // test mutates the env at a time.
        unsafe {
            env::set_var("HOME", new_home);
            env::set_var("LOFT_HOME", new_home);
        }
        Self {
            prev_home,
            prev_loft_home,
            _lock: lock,
        }
    }
}

impl Drop for HomeGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.prev_home {
                Some(p) => env::set_var("HOME", p),
                None => env::remove_var("HOME"),
            }
            match &self.prev_loft_home {
                Some(p) => env::set_var("LOFT_HOME", p),
                None => env::remove_var("LOFT_HOME"),
            }
        }
    }
}

/// Atomically swap LOFT_REGISTRY_URL.
struct RegUrlGuard {
    prev: Option<String>,
    /// As in [`HomeGuard`].
    _lock: std::sync::MutexGuard<'static, ()>,
}
static REG_URL_LOCK: Mutex<()> = Mutex::new(());

impl RegUrlGuard {
    fn set(new_url: &str) -> Self {
        let lock = REG_URL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = env::var("LOFT_REGISTRY_URL").ok();
        unsafe {
            env::set_var("LOFT_REGISTRY_URL", new_url);
        }
        Self { prev, _lock: lock }
    }
}

impl Drop for RegUrlGuard {
    fn drop(&mut self) {
        unsafe {
            if let Some(p) = &self.prev {
                env::set_var("LOFT_REGISTRY_URL", p);
            } else {
                env::remove_var("LOFT_REGISTRY_URL");
            }
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────

// @P332 FIXED 2026-05-26: previously `report.installed.len()` returned 0 on
// Windows because the test isolated the registry via `HOME`, which
// `dirs::home_dir()` ignores on Windows — installs leaked into the real
// profile and cross-run caching skipped them.  `cache_dir()` now honours
// `LOFT_HOME` (set by `HomeGuard` alongside `HOME`), so isolation is
// cross-platform and the Windows gate is removed.
#[test]
fn end_to_end_install_against_fixture_server() {
    let tmp = tmpdir("end_to_end_install_against_fixture_server");

    // 1. Build a real package tarball.
    let pkg_dir = make_sample_package("e2e", "0.1.0", &tmp);
    let pkg_out = loft::package::package_create(&pkg_dir, Some(&tmp)).expect("package_create");
    let tarball_bytes = fa::read(&pkg_out.tarball).expect("read tarball");

    // 2. Stand up the fixture server with index.json + tarball.
    let mut files = HashMap::new();
    // Fill the index AFTER we know the server URL, so the entries
    // can point at the right host.  Start the server with an empty
    // file map, then update it.
    files.insert("/placeholder".to_string(), b"placeholder".to_vec());
    let server = FixtureServer::new(files);

    let tarball_url = server.url_for("/e2e-0.1.0.tar.gz");
    let index_json = format!(
        r#"{{
            "schema_version": 1,
            "updated": "2026-05-24T00:00:00Z",
            "packages": {{
                "e2e": {{
                    "description": "End-to-end test fixture",
                    "categories": ["test"],
                    "versions": {{
                        "0.1.0": {{
                            "url": "{}",
                            "sha256": "{}",
                            "size": {},
                            "loft": ">=0.8",
                            "published": "2026-05-24T00:00:00Z"
                        }}
                    }}
                }}
            }}
        }}"#,
        tarball_url, pkg_out.sha256, pkg_out.size
    );

    {
        let mut map = server.files.lock().unwrap();
        map.insert("/index.json".to_string(), index_json.clone().into_bytes());
        map.insert("/e2e-0.1.0.tar.gz".to_string(), tarball_bytes.clone());
    }

    // 3. Point loft at the fixture.
    let home_dir = tmpdir("end_to_end_home");
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));

    // 4. Run the install.
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true, // skip TTL on first run
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: false,
        lock_path: None,
        ..Default::default()
    };
    // `loft.lock` is written into cwd — temporarily move to a fresh
    // dir so we don't dirty the dev's working tree.
    let prev_cwd = env::current_dir().expect("cwd");
    let install_cwd = tmpdir("end_to_end_install_cwd");
    fa::set_current_dir(&install_cwd).expect("chdir");

    let report = loft::install::install_one("e2e", None, &opts).expect("install_one");
    assert_eq!(report.installed.len(), 1);
    assert_eq!(
        report.installed[0],
        ("e2e".to_string(), "0.1.0".to_string())
    );

    // 5. Cache dir contains the extracted package.
    let extracted = home_dir.join(".loft").join("registry").join("e2e-0.1.0");
    assert!(
        fa::exists(&extracted),
        "extracted dir missing: {extracted:?}"
    );
    assert!(fa::exists(extracted.join("loft.toml")), "loft.toml missing");
    assert!(
        fa::exists(extracted.join("src").join("e2e.loft")),
        "src missing"
    );
    assert!(fa::exists(extracted.join("README.md")), "README missing");

    // 6. Extracted contents match the original source.
    let original_src =
        fa::read_to_string(pkg_dir.join("src").join("e2e.loft")).expect("read original src");
    let extracted_src =
        fa::read_to_string(extracted.join("src").join("e2e.loft")).expect("read extracted src");
    assert_eq!(
        original_src, extracted_src,
        "extracted source bytes differ from original"
    );

    // 7. loft.lock written with the expected fields.
    let lock_path = install_cwd.join("loft.lock");
    let lock = loft::lockfile::read_lockfile(&lock_path)
        .expect("io")
        .expect("Some");
    assert_eq!(lock.packages.len(), 1);
    let p = &lock.packages[0];
    assert_eq!(p.name, "e2e");
    assert_eq!(p.version, "0.1.0");
    assert_eq!(p.url, tarball_url);
    assert_eq!(p.sha256, pkg_out.sha256);
    assert_eq!(p.source, "registry");

    // 8. Re-running install is idempotent — re-uses cache.
    let report2 = loft::install::install_one("e2e", None, &opts).expect("install_one #2");
    assert_eq!(report2.installed.len(), 0);
    assert_eq!(report2.skipped_cached.len(), 1);

    // Restore cwd before tmpdir cleanup.
    fa::set_current_dir(prev_cwd).ok();

    // Cleanup.
    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    let _ = fa::remove_dir_all(&install_cwd);
}

/// A `skip_lockfile` install lands the package but writes NO lockfile — the mode
/// auto-install uses when a transitive dep is discovered while parsing a file
/// already inside the registry cache (there is no consumer project to record, and
/// the walk-up would otherwise write `loft.lock` into the immutable cache: a stray
/// file on Unix, an ENOENT that aborts resolution on Windows). The install itself
/// must still succeed so `use <dep>` resolves.
#[test]
fn skip_lockfile_installs_without_writing_a_lockfile() {
    let tmp = tmpdir("skip_lockfile_installs_without_writing_a_lockfile");

    let pkg_dir = make_sample_package("skiplock", "0.1.0", &tmp);
    let pkg_out = loft::package::package_create(&pkg_dir, Some(&tmp)).expect("package_create");
    let tarball_bytes = fa::read(&pkg_out.tarball).expect("read tarball");

    let mut files = HashMap::new();
    files.insert("/placeholder".to_string(), b"placeholder".to_vec());
    let server = FixtureServer::new(files);
    let tarball_url = server.url_for("/skiplock-0.1.0.tar.gz");
    let index_json = format!(
        r#"{{
            "schema_version": 1,
            "updated": "2026-05-24T00:00:00Z",
            "packages": {{
                "skiplock": {{
                    "description": "skip-lockfile fixture",
                    "categories": ["test"],
                    "versions": {{
                        "0.1.0": {{
                            "url": "{}",
                            "sha256": "{}",
                            "size": {},
                            "loft": ">=0.8",
                            "published": "2026-05-24T00:00:00Z"
                        }}
                    }}
                }}
            }}
        }}"#,
        tarball_url, pkg_out.sha256, pkg_out.size
    );
    {
        let mut map = server.files.lock().unwrap();
        map.insert("/index.json".to_string(), index_json.into_bytes());
        map.insert("/skiplock-0.1.0.tar.gz".to_string(), tarball_bytes);
    }

    let home_dir = tmpdir("skip_lockfile_home");
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));

    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: true,
        lock_path: None,
        ..Default::default()
    };
    let prev_cwd = env::current_dir().expect("cwd");
    let install_cwd = tmpdir("skip_lockfile_install_cwd");
    fa::set_current_dir(&install_cwd).expect("chdir");

    let report = loft::install::install_one("skiplock", None, &opts).expect("install_one");

    // Restore cwd before any assertion can unwind.
    fa::set_current_dir(&prev_cwd).ok();

    // The package installed…
    assert_eq!(report.installed.len(), 1, "package should install");
    assert!(
        fa::exists(home_dir.join(".loft/registry/skiplock-0.1.0/loft.toml")),
        "extracted package missing"
    );
    // …but NO lockfile was written, in cwd or anywhere the default path would land.
    assert!(
        !fa::exists(install_cwd.join("loft.lock")),
        "skip_lockfile must not write a lockfile"
    );

    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    let _ = fa::remove_dir_all(&install_cwd);
}

#[test]
fn install_rejects_tarball_with_wrong_sha256() {
    let tmp = tmpdir("install_rejects_tarball_with_wrong_sha256");

    // Build a tarball but advertise a WRONG sha256 in the index.
    let pkg_dir = make_sample_package("badsha", "0.1.0", &tmp);
    let pkg_out = loft::package::package_create(&pkg_dir, Some(&tmp)).expect("package_create");
    let tarball_bytes = fa::read(&pkg_out.tarball).expect("read");

    let mut files = HashMap::new();
    files.insert("/badsha-0.1.0.tar.gz".to_string(), tarball_bytes);
    let server = FixtureServer::new(files);
    let tarball_url = server.url_for("/badsha-0.1.0.tar.gz");

    let wrong_sha = "0000000000000000000000000000000000000000000000000000000000000000";
    let index_json = format!(
        r#"{{
            "schema_version": 1,
            "updated": "2026-05-24T00:00:00Z",
            "packages": {{
                "badsha": {{
                    "versions": {{
                        "0.1.0": {{
                            "url": "{}",
                            "sha256": "{}",
                            "size": {},
                            "loft": ">=0.8",
                            "published": "2026-05-24T00:00:00Z"
                        }}
                    }}
                }}
            }}
        }}"#,
        tarball_url, wrong_sha, pkg_out.size
    );
    server
        .files
        .lock()
        .unwrap()
        .insert("/index.json".to_string(), index_json.into_bytes());

    let home_dir = tmpdir("install_rejects_bad_sha_home");
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));

    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: false,
        lock_path: None,
        ..Default::default()
    };
    let prev_cwd = env::current_dir().expect("cwd");
    let install_cwd = tmpdir("install_rejects_bad_sha_cwd");
    fa::set_current_dir(&install_cwd).expect("chdir");

    let result = loft::install::install_one("badsha", None, &opts);
    assert!(result.is_err(), "install should reject mismatched sha256");
    let err = result.unwrap_err();
    assert!(err.contains("sha256 mismatch"), "msg: {err}");

    fa::set_current_dir(prev_cwd).ok();
    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    let _ = fa::remove_dir_all(&install_cwd);
}

#[test]
fn install_rejects_missing_package_in_index() {
    let tmp = tmpdir("install_rejects_missing_package");

    let mut files = HashMap::new();
    let index_json = r#"{
        "schema_version": 1,
        "updated": "2026-05-24T00:00:00Z",
        "packages": {}
    }"#;
    files.insert("/index.json".to_string(), index_json.as_bytes().to_vec());
    let server = FixtureServer::new(files);

    let home_dir = tmpdir("install_missing_pkg_home");
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));

    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: false,
        lock_path: None,
        ..Default::default()
    };
    let prev_cwd = env::current_dir().expect("cwd");
    let install_cwd = tmpdir("install_missing_pkg_cwd");
    fa::set_current_dir(&install_cwd).expect("chdir");

    let result = loft::install::install_one("does-not-exist", None, &opts);
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.contains("not found in registry"), "msg: {err}");

    fa::set_current_dir(prev_cwd).ok();
    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    let _ = fa::remove_dir_all(&install_cwd);
}

/// Several processes resolving one `use <pkg>` at once — a server and its clients, or
/// nextest's one process per test — each install the same package into one cache.  The
/// scratch names they share (the tarball beside the cache, `loft.lock.tmp`) let one
/// install delete or rename away the other's file, and an extraction over a directory
/// another install is still filling could be read half-written.  Every install must
/// succeed, and what lands must be whole.
#[test]
fn concurrent_installs_of_one_package_all_succeed() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 6;
    let tmp = tmpdir("concurrent_installs");
    let pkg_dir = make_sample_package("race", "0.1.0", &tmp);
    let pkg_out = loft::package::package_create(&pkg_dir, Some(&tmp)).expect("package_create");
    let tarball_bytes = fa::read(&pkg_out.tarball).expect("read tarball");
    let original_src = fa::read_to_string(pkg_dir.join("src").join("race.loft")).expect("src");

    let mut files = HashMap::new();
    files.insert("/placeholder".to_string(), b"placeholder".to_vec());
    let server = FixtureServer::new(files);
    let index_json = format!(
        r#"{{
            "schema_version": 1,
            "updated": "2026-05-24T00:00:00Z",
            "packages": {{
                "race": {{
                    "versions": {{
                        "0.1.0": {{
                            "url": "{}",
                            "sha256": "{}",
                            "size": {},
                            "loft": ">=0.8",
                            "published": "2026-05-24T00:00:00Z"
                        }}
                    }}
                }}
            }}
        }}"#,
        server.url_for("/race-0.1.0.tar.gz"),
        pkg_out.sha256,
        pkg_out.size
    );
    {
        let mut map = server.files.lock().unwrap();
        map.insert("/index.json".to_string(), index_json.into_bytes());
        map.insert("/race-0.1.0.tar.gz".to_string(), tarball_bytes);
    }
    for round in 0..ROUNDS {
        let home_dir = tmpdir(&format!("concurrent_installs_home_{round}"));
        // Home first, then the URL: the order every test in this file takes the two locks.
        let _home = HomeGuard::set(&home_dir);
        let _reg = RegUrlGuard::set(&server.url_for("/index.json"));
        let lock_path = home_dir.join("project").join("loft.lock");
        fa::create_dir_all(lock_path.parent().unwrap()).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(THREADS));
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                let barrier = Arc::clone(&barrier);
                let lock_path = lock_path.clone();
                thread::spawn(move || {
                    let opts = loft::install::InstallOptions {
                        allow_unsigned: true,
                        refresh: true,
                        offline: false,
                        allow_prerelease: false,
                        allow_stale: false,
                        skip_lockfile: false,
                        lock_path: Some(lock_path),
                        ..Default::default()
                    };
                    barrier.wait();
                    loft::install::install_one("race", None, &opts)
                })
            })
            .collect();
        let mut placed = 0;
        for w in workers {
            let report = w
                .join()
                .expect("install thread panicked")
                .unwrap_or_else(|e| panic!("round {round}: a concurrent install failed: {e}"));
            assert_eq!(
                report.installed.len() + report.skipped_cached.len(),
                1,
                "round {round}: each install accounts for the one package"
            );
            placed += report.installed.len();
        }
        assert!(placed >= 1, "round {round}: nobody installed the package");
        let extracted = home_dir.join(".loft/registry/race-0.1.0");
        assert_eq!(
            fa::read_to_string(extracted.join("src").join("race.loft")).expect("extracted src"),
            original_src,
            "round {round}: the extracted source is whole"
        );
        let lock = loft::lockfile::read_lockfile(&lock_path)
            .expect("read lockfile")
            .expect("a lockfile was written");
        assert_eq!(lock.packages.len(), 1, "round {round}: one locked package");
        assert_eq!(lock.packages[0].name, "race");
        let strays: Vec<_> = fa::read_dir(home_dir.join(".loft/registry"))
            .unwrap()
            .into_iter()
            .chain(fa::read_dir(lock_path.parent().unwrap()).unwrap())
            .map(|e| e.file_name().unwrap_or_default().to_string())
            // (The install keeps the archive beside the folder.)
            .filter(|n| n != "race-0.1.0.tar.gz")
            .filter(|n| n.contains(".tmp") || n.ends_with(".tar.gz") || n.starts_with(".staging"))
            .collect();
        assert!(
            strays.is_empty(),
            "round {round}: scratch left behind: {strays:?}"
        );
        drop(_reg);
        drop(_home);
        let _ = fa::remove_dir_all(&home_dir);
    }
    let _ = fa::remove_dir_all(&tmp);
}

// ── Tarball extract roundtrip ─────────────────────────────────────

/// `loft package` → `extract_tarball` → directory tree matches the
/// original.  The missing roundtrip test called out in the audit.
#[test]
fn extract_tarball_roundtrip_matches_original() {
    let tmp = tmpdir("extract_tarball_roundtrip");

    let pkg_dir = make_sample_package("rt", "0.1.0", &tmp);
    let pkg_out = loft::package::package_create(&pkg_dir, Some(&tmp)).expect("package_create");

    let extract_root = tmp.join("extracted");
    loft::registry_index::extract_tarball(&pkg_out.tarball, &extract_root)
        .expect("extract_tarball");

    let inside = extract_root.join("rt-0.1.0");
    assert!(fa::exists(&inside), "extracted root missing");
    assert!(fa::exists(inside.join("loft.toml")), "loft.toml missing");
    assert!(
        fa::exists(inside.join("src").join("rt.loft")),
        "src missing"
    );
    assert!(fa::exists(inside.join("README.md")), "README missing");

    let original = fa::read(pkg_dir.join("src").join("rt.loft")).unwrap();
    let extracted = fa::read(inside.join("src").join("rt.loft")).unwrap();
    assert_eq!(original, extracted, "src bytes differ after roundtrip");

    let _ = fa::remove_dir_all(&tmp);
}

/// Transitive install: a depends on b, both in the fixture
/// registry.  Verify the resolver+download pipeline walks deps and
/// extracts both packages.
// @P332 FIXED 2026-05-26 — see `end_to_end_install_against_fixture_server`
// (the `LOFT_HOME` cross-platform isolation fix); Windows gate removed.
#[test]
fn end_to_end_install_with_transitive_dep() {
    let tmp = tmpdir("end_to_end_install_with_transitive_dep");

    // Build two packages — a (depends on b) and b.
    let a_src_root = tmp.join("a_src");
    fa::create_dir_all(&a_src_root).unwrap();
    let a_dir = make_sample_package("ta", "0.1.0", &a_src_root);
    let a_out_dir = tmp.join("a_out");
    fa::create_dir_all(&a_out_dir).unwrap();
    let a_out = loft::package::package_create(&a_dir, Some(&a_out_dir)).expect("a pkg");
    let b_src_root = tmp.join("b_src");
    fa::create_dir_all(&b_src_root).unwrap();
    let b_dir = make_sample_package("tb", "0.1.0", &b_src_root);
    let b_out_dir = tmp.join("b_out");
    fa::create_dir_all(&b_out_dir).unwrap();
    let b_out = loft::package::package_create(&b_dir, Some(&b_out_dir)).expect("b pkg");

    let a_bytes = fa::read(&a_out.tarball).unwrap();
    let b_bytes = fa::read(&b_out.tarball).unwrap();

    let mut files = HashMap::new();
    files.insert("/ta-0.1.0.tar.gz".to_string(), a_bytes);
    files.insert("/tb-0.1.0.tar.gz".to_string(), b_bytes);
    let server = FixtureServer::new(files);

    let index_json = format!(
        r#"{{
            "schema_version": 1,
            "updated": "2026-05-24T00:00:00Z",
            "packages": {{
                "ta": {{
                    "versions": {{
                        "0.1.0": {{
                            "url": "{}",
                            "sha256": "{}",
                            "size": {},
                            "loft": ">=0.8",
                            "deps": {{"tb": "^0.1"}},
                            "published": "2026-05-24T00:00:00Z"
                        }}
                    }}
                }},
                "tb": {{
                    "versions": {{
                        "0.1.0": {{
                            "url": "{}",
                            "sha256": "{}",
                            "size": {},
                            "loft": ">=0.8",
                            "published": "2026-05-24T00:00:00Z"
                        }}
                    }}
                }}
            }}
        }}"#,
        server.url_for("/ta-0.1.0.tar.gz"),
        a_out.sha256,
        a_out.size,
        server.url_for("/tb-0.1.0.tar.gz"),
        b_out.sha256,
        b_out.size,
    );
    server
        .files
        .lock()
        .unwrap()
        .insert("/index.json".to_string(), index_json.into_bytes());

    let home_dir = tmpdir("end_to_end_transitive_home");
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));

    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: false,
        lock_path: None,
        ..Default::default()
    };
    let prev_cwd = env::current_dir().expect("cwd");
    let install_cwd = tmpdir("end_to_end_transitive_cwd");
    fa::set_current_dir(&install_cwd).expect("chdir");

    let report = loft::install::install_one("ta", None, &opts).expect("install_one");
    // Both ta and tb should be installed.
    let names: Vec<&str> = report.installed.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"ta"), "ta missing from report: {names:?}");
    assert!(names.contains(&"tb"), "tb missing from report: {names:?}");

    let reg = home_dir.join(".loft").join("registry");
    assert!(fa::exists(reg.join("ta-0.1.0")));
    assert!(fa::exists(reg.join("tb-0.1.0")));

    // Lockfile has both with the dep edge recorded.
    let lock = loft::lockfile::read_lockfile(&install_cwd.join("loft.lock"))
        .expect("io")
        .expect("Some");
    assert_eq!(lock.packages.len(), 2);
    let ta_lock = lock.packages.iter().find(|p| p.name == "ta").expect("ta");
    assert_eq!(ta_lock.deps, vec!["tb"]);

    fa::set_current_dir(prev_cwd).ok();
    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    let _ = fa::remove_dir_all(&install_cwd);
}

/// @C166 — a range a published library declares stays in the API line of its floor: `ta`
/// asks `tb >=0.1.0` and gets tb 0.1.5, the newest still a drop-in for 0.1, not tb 0.2.0,
/// which declares a break (`api_compatible_with = "0.2.0"`).  The project asking for
/// `tb >=0.1.0` itself gets 0.2.0: its own range is its choice.  Fails on a build that
/// resolves a library's range to the newest regardless of the line.
#[test]
fn a_librarys_range_stays_in_the_api_line_of_its_floor() {
    let tmp = tmpdir("a_librarys_range_stays_in_the_api_line");
    let mut files = HashMap::new();
    let mut rows = Vec::new();
    for (name, version, deps, api) in [
        ("ta", "0.1.0", r#"{"tb": ">=0.1.0"}"#, ""),
        ("tb", "0.1.0", "{}", ""),
        ("tb", "0.1.5", "{}", r#""api_compatible_with": "0.1.0","#),
        ("tb", "0.2.0", "{}", r#""api_compatible_with": "0.2.0","#),
    ] {
        let src = tmp.join(format!("{name}-{version}-src"));
        fa::create_dir_all(&src).unwrap();
        let dir = make_sample_package(name, version, &src);
        let out_dir = tmp.join(format!("{name}-{version}-out"));
        fa::create_dir_all(&out_dir).unwrap();
        let out = loft::package::package_create(&dir, Some(&out_dir)).expect("package");
        let path = format!("/{name}-{version}.tar.gz");
        files.insert(path.clone(), fa::read(&out.tarball).unwrap());
        rows.push((name, version, deps, api, path, out.sha256, out.size));
    }
    let server = FixtureServer::new(files);
    let entry = |name: &str| {
        rows.iter()
            .filter(|r| r.0 == name)
            .map(|(_, v, deps, api, path, sha, size)| {
                format!(
                    r#""{v}": {{"url": "{}", "sha256": "{sha}", "size": {size}, "loft": ">=0.8", {api} "deps": {deps}, "published": "2026-11-16T00:00:00Z"}}"#,
                    server.url_for(path)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let index_json = format!(
        r#"{{"schema_version": 1, "updated": "2026-11-16T00:00:00Z", "packages": {{"ta": {{"versions": {{{}}}}}, "tb": {{"versions": {{{}}}}}}}}}"#,
        entry("ta"),
        entry("tb")
    );
    server
        .files
        .lock()
        .unwrap()
        .insert("/index.json".to_string(), index_json.into_bytes());

    let home_dir = tmpdir("a_librarys_range_stays_in_the_api_line_home");
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: false,
        lock_path: None,
        ..Default::default()
    };
    let prev_cwd = env::current_dir().expect("cwd");
    let locked_tb = |dir: &Path| {
        loft::lockfile::read_lockfile(&dir.join("loft.lock"))
            .expect("io")
            .expect("a lock")
            .packages
            .iter()
            .find(|p| p.name == "tb")
            .map(|p| p.version.clone())
    };

    let via_library = tmpdir("a_librarys_range_stays_in_the_api_line_lib");
    fa::set_current_dir(&via_library).expect("chdir");
    loft::install::install_one("ta", None, &opts).expect("install ta");
    let through_ta = locked_tb(&via_library);

    let direct = tmpdir("a_librarys_range_stays_in_the_api_line_direct");
    fa::set_current_dir(&direct).expect("chdir");
    loft::install::install_one("tb", Some(">=0.1.0"), &opts).expect("install tb");
    let asked_directly = locked_tb(&direct);

    fa::set_current_dir(prev_cwd).ok();
    drop(_reg);
    drop(_home);
    for d in [&tmp, &home_dir, &via_library, &direct] {
        let _ = fa::remove_dir_all(d);
    }
    assert_eq!(
        through_ta.as_deref(),
        Some("0.1.5"),
        "ta's range keeps tb in its API line"
    );
    assert_eq!(
        asked_directly.as_deref(),
        Some("0.2.0"),
        "the project's own range takes the newest"
    );
}

/// @C167 — a `security_critical` advisory refuses the install of the release it names, before
/// anything is fetched, naming the advisory and the fixed release; the fixed release installs.
/// Fails on a build that only prints the advisory and installs anyway.
#[test]
fn a_security_critical_advisory_refuses_the_install() {
    let tmp = tmpdir("a_security_critical_advisory_refuses");
    let mut files = HashMap::new();
    let mut rows = Vec::new();
    for version in ["0.1.0", "0.1.1"] {
        let src = tmp.join(format!("ax-{version}-src"));
        fa::create_dir_all(&src).unwrap();
        let dir = make_sample_package("ax", version, &src);
        let out_dir = tmp.join(format!("ax-{version}-out"));
        fa::create_dir_all(&out_dir).unwrap();
        let out = loft::package::package_create(&dir, Some(&out_dir)).expect("package");
        let path = format!("/ax-{version}.tar.gz");
        files.insert(path.clone(), fa::read(&out.tarball).unwrap());
        rows.push((version, path, out.sha256, out.size));
    }
    files.insert(
        "/advisories.json".to_string(),
        r#"{"schema_version": 1, "updated": "2026-11-16T00:00:00Z", "retention_days": 90,
            "advisories": [{"id": "LOFT-TEST-0001",
              "packages": [{"name": "ax", "affected": "<0.1.1", "fixed_in": "0.1.1"}],
              "severity": "security_critical", "summary": "a test vulnerability",
              "published": "2026-11-16T00:00:00Z", "references": []}]}"#
            .as_bytes()
            .to_vec(),
    );
    let server = FixtureServer::new(files);
    let versions = rows
        .iter()
        .map(|(v, path, sha, size)| {
            format!(
                r#""{v}": {{"url": "{}", "sha256": "{sha}", "size": {size}, "loft": ">=0.8", "published": "2026-11-16T00:00:00Z"}}"#,
                server.url_for(path)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let index_json = format!(
        r#"{{"schema_version": 1, "updated": "2026-11-16T00:00:00Z", "packages": {{"ax": {{"versions": {{{versions}}}}}}}}}"#
    );
    server
        .files
        .lock()
        .unwrap()
        .insert("/index.json".to_string(), index_json.into_bytes());

    let home_dir = tmpdir("a_security_critical_advisory_refuses_home");
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: true,
        lock_path: None,
        ..Default::default()
    };
    let refused = loft::install::install_one("ax", Some("0.1.0"), &opts);
    let fixed = loft::install::install_one("ax", Some("0.1.1"), &opts);
    let extracted = home_dir.join(".loft").join("registry").join("ax-0.1.0");
    let refused_left_nothing = !fa::exists(&extracted);

    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    let why = refused.expect_err("the affected release is refused");
    assert!(
        why.contains("LOFT-TEST-0001") && why.contains("loft install ax@0.1.1"),
        "the refusal names the advisory and the fix: {why}"
    );
    assert!(
        refused_left_nothing,
        "nothing of the refused release was extracted"
    );
    fixed.expect("the fixed release installs");
}

/// @C167 — a program that LOADS a release a `security_critical` advisory names does not
/// build: the parse reports an error naming the advisory and the fixed release.  The pin is
/// a script's sidecar lock on `ax` 0.1.0, which is installed.
///
/// Two cells, one pin, feeds that differ only in the affected range:
/// - `<0.1.1` covers 0.1.0 — an error carrying `LOFT-TEST-0002` and `loft install ax@0.1.1`;
/// - `<0.1.0` does not — no error, and `ax::id()` resolved, so the package was loaded and the
///   first cell's error is the advisory's and not a failed `use`.
///
/// The feed is handed to the parser (`advisory_feed`): the cached one counts only when the
/// registry's own keys signed it, which no test can do.  Fails on a build whose load does not
/// read the advisories (the `check_advisory` call in `resolve_registry_installed` removed).
#[test]
fn a_security_critical_advisory_refuses_the_load() {
    let tmp = tmpdir("advisory_refuses_the_load");
    let home_dir = tmpdir("advisory_refuses_the_load_home");
    let entries = publish_versions(&tmp, "ax", &["0.1.0", "0.1.1"], "");
    let index = tmp.join("index.json");
    write_file(&index, &index_of(&[("ax", &entries)]));
    let sha = entries[0]
        .split(r#""sha256":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the 0.1.0 row names its sha256")
        .to_string();
    let script = tmp.join("s.loft");
    write_file(&script, "use ax;\n\nfn main() {\n  println(ax::id());\n}\n");
    let sidecar = tmp.join("s.loft.lock");
    write_file(
        &sidecar,
        &format!(
            "schema_version = 1\n\n[[package]]\nname = \"ax\"\nversion = \"0.1.0\"\n\
             url = \"file:///ax-0.1.0.tar.gz\"\nsha256 = \"{sha}\"\nsource = \"registry\"\n"
        ),
    );
    let feed = |affected: &str| {
        loft::registry_advisories::parse_advisories(&format!(
            r#"{{"schema_version": 1, "updated": "2026-11-20T00:00:00Z", "retention_days": 90,
                "advisories": [{{"id": "LOFT-TEST-0002",
                  "packages": [{{"name": "ax", "affected": "{affected}", "fixed_in": "0.1.1"}}],
                  "severity": "security_critical", "summary": "a test vulnerability",
                  "published": "2026-11-20T00:00:00Z", "references": []}}]}}"#
        ))
        .expect("the test feed parses")
    };

    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&common::file_url(&index));
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        lock_path: Some(sidecar.clone()),
        skip_lockfile: true,
        ..Default::default()
    };
    let pin = loft::install::constraint_for(Some("0.1.0"), None);
    let installed = loft::install::install_one("ax", pin.as_deref(), &opts);
    let load = |affected: &str| {
        let mut p = loft::parser::Parser::new();
        p.parse_dir("default", true, true)
            .expect("the standard library");
        p.advisory_feed = Some(feed(affected));
        p.parse(&script.to_string_lossy(), false);
        (
            p.diagnostics.level() >= loft::diagnostics::Level::Error,
            p.diagnostics.lines().join("\n"),
        )
    };
    let (covered_refused, covered_said) = load("<0.1.1");
    let (clear_refused, clear_said) = load("<0.1.0");

    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    installed.expect("ax 0.1.0 installs: no feed is hosted beside this index");
    assert!(
        !clear_refused,
        "a release outside the affected range loads: {clear_said}"
    );
    assert!(
        covered_refused,
        "a release inside the affected range is refused: {covered_said}"
    );
    assert!(
        covered_said.contains("LOFT-TEST-0002") && covered_said.contains("loft install ax@0.1.1"),
        "the refusal names the advisory and the fix: {covered_said}"
    );
}

/// @C167 — a build that ships asks the registry for the advisory feed before it reads the
/// cached one; an ordinary build never asks.  The program stops at its first error, which
/// comes after the feed was asked for, so no compiler is needed.  The home holds one
/// installed registry package (a home with none is not asked for).
///
/// Three runs against one fixture registry, counting requests for `/advisories.json`:
/// `--native` asks 0 times; `--ship --native` asks once; a second `--ship --native` within
/// the hour adds none (the fixture hosts no feed, so there is no cache to be fresh — the
/// record of having asked is what stops it).  Fails on a build with no refresh (1 → 0).
#[test]
fn a_shipped_build_asks_for_the_advisory_feed() {
    let tmp = tmpdir("a_shipped_build_asks");
    let home = tmp.join("home");
    fa::create_dir_all(home.join(".loft/registry/ax-0.1.0")).unwrap();
    let script = tmp.join("stops.loft");
    write_file(&script, "fn main() {\n  no_such_function();\n}\n");
    let server = FixtureServer::new(HashMap::new());
    let asked_after = |args: &[&str]| {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.args(args)
            .arg(&script)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env_remove("LOFT_OFFLINE")
            .env("HOME", &home)
            .env("LOFT_HOME", &home)
            .env("XDG_CACHE_HOME", tmp.join("cache"))
            .env("LOFT_REGISTRY_URL", server.url_for("/index.json"))
            .env("LOFT_TIMEOUT", "120");
        let out = cmd.output().expect("spawn loft");
        assert!(
            !out.status.success(),
            "{args:?}: the program has an error and must not build"
        );
        server
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.as_str() == "/advisories.json")
            .count()
    };
    let plain = asked_after(&["--native"]);
    let shipped = asked_after(&["--ship", "--native"]);
    let again = asked_after(&["--ship", "--native"]);
    drop(server);
    let _ = fa::remove_dir_all(&tmp);
    assert_eq!(plain, 0, "an ordinary build reads the cache and never asks");
    assert_eq!(shipped, 1, "a shipped build asks for the feed");
    assert_eq!(again, 1, "and not again within the hour");
}

// Guards the finding written up in doc/security/2026-11-registry-index-signature.md.
/// An index that carries bytes which are not a signature is not an UNSIGNED index, and
/// `allow_unsigned` does not waive it: whoever serves a changed index and cannot sign it can
/// always serve a `.sig` of the wrong length.  Two registries serving the same index, each
/// installed into a fresh home with `allow_unsigned` on:
/// - no `.sig` at all — the install succeeds (the waiver's own case, and the control that
///   this index installs);
/// - a one-byte `.sig` — refused, and nothing is extracted.
///
/// Fails on a build that waives a malformed signature (the second install succeeds).
#[test]
fn a_wrong_length_signature_is_not_an_unsigned_index() {
    let tmp = tmpdir("wrong_length_signature");
    let entries = publish_versions(&tmp, "sg", &["0.1.0"], "");
    let index = index_of(&[("sg", &entries)]).into_bytes();
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        skip_lockfile: true,
        ..Default::default()
    };
    let install_from = |tag: &str, files: HashMap<String, Vec<u8>>| {
        let server = FixtureServer::new(files);
        let home = tmpdir(&format!("wrong_length_signature_{tag}"));
        let _home = HomeGuard::set(&home);
        let _reg = RegUrlGuard::set(&server.url_for("/index.json"));
        let result = loft::install::install_one("sg", Some("0.1.0"), &opts).map(|_| ());
        let extracted = fa::exists(home.join(".loft/registry/sg-0.1.0"));
        drop(_reg);
        drop(_home);
        let _ = fa::remove_dir_all(&home);
        (result, extracted)
    };
    let unsigned = install_from(
        "none",
        HashMap::from([("/index.json".to_string(), index.clone())]),
    );
    let wrong_length = install_from(
        "one_byte",
        HashMap::from([
            ("/index.json".to_string(), index),
            ("/index.json.sig".to_string(), vec![0x2a]),
        ]),
    );
    let _ = fa::remove_dir_all(&tmp);
    unsigned
        .0
        .expect("an index with no signature installs under the waiver");
    assert!(unsigned.1, "and its package is extracted");
    let why = wrong_length
        .0
        .expect_err("a one-byte signature is refused under the waiver too");
    assert!(why.contains("malformed"), "the refusal says why: {why}");
    assert!(!wrong_length.1, "and nothing of it is extracted");
}

// ── loft search S4 — offline cache fallback ───────────────────────

/// PKG.REG R8 (search S4): when the registry is unreachable but a cached index
/// exists, the read-only discovery loader serves the cache and flags it
/// (`stale_fallback`), while the install-path loader still surfaces the error
/// — the contained-blast-radius invariant for the fallback.
#[test]
fn load_index_reporting_falls_back_to_cache_when_registry_unreachable() {
    let tmp = tmpdir("search_offline_fallback");

    let index_json = r#"{
        "schema_version": 1,
        "updated": "2026-06-19T00:00:00Z",
        "packages": {
            "regex": {
                "description": "Regular expressions",
                "categories": ["text"],
                "versions": {
                    "0.2.0": {
                        "url": "https://example.com/regex-0.2.0.tar.gz",
                        "sha256": "abc",
                        "size": 1,
                        "loft": ">=0.8",
                        "triggers": ["matches:text"],
                        "published": "2026-06-19T00:00:00Z"
                    }
                }
            }
        }
    }"#;

    let mut files = HashMap::new();
    files.insert("/index.json".to_string(), index_json.as_bytes().to_vec());
    let server = FixtureServer::new(files);

    let home_dir = tmpdir("search_offline_home");
    let _home = HomeGuard::set(&home_dir);

    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true, // force a fetch attempt each call (bypass the TTL)
        offline: false,
        allow_prerelease: false,
        allow_stale: false,
        skip_lockfile: false,
        lock_path: None,
        ..Default::default()
    };

    // 1. Reachable registry → fresh fetch primes the cache; not a fallback.
    {
        let _reg = RegUrlGuard::set(&server.url_for("/index.json"));
        let loaded = loft::install::load_index_reporting(&opts).expect("fresh fetch");
        assert!(!loaded.stale_fallback, "a fresh fetch is not a fallback");
        assert!(loaded.index.packages.contains_key("regex"));
    }

    // 2. Unreachable registry (dead port) + refresh → fall back to the primed
    //    cache, flagged stale.
    {
        let _reg = RegUrlGuard::set("http://127.0.0.1:1/index.json");
        let loaded =
            loft::install::load_index_reporting(&opts).expect("cache fallback on fetch failure");
        assert!(
            loaded.stale_fallback,
            "unreachable registry + primed cache must report stale_fallback"
        );
        assert!(loaded.index.packages.contains_key("regex"));

        // The install-path loader must NOT silently use the stale cache.
        assert!(
            loft::install::load_index(&opts).is_err(),
            "load_index (install path) must surface the fetch error, not fall back"
        );
    }

    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
}

/// @PLN143 — a pinned script's sidecar decides which version is INSTALLED, and the run
/// does not amend it.
///
/// The two halves were one field before: `lock_path` meant both "the lock that governs"
/// and "the lock to write", so arc C2 — which stopped a run from writing — also stopped
/// it from reading. A sidecar pinning 0.1.0 then loaded 0.1.0 when the cache already had
/// it and INSTALLED the newest when it did not, so a fresh box quietly ran a different
/// program than the machine that pinned it.
///
/// Both versions are published here, so "it installed the pin" cannot pass by there
/// being nothing else to resolve to. `file://` serves the index and both tarballs — the
/// full path runs (resolve → download → sha256 → extract) with no socket.
#[test]
fn a_sidecar_pin_decides_the_install_and_is_not_rewritten() {
    let tmp = tmpdir("a_sidecar_pin_decides_the_install");
    let home_dir = tmpdir("a_sidecar_pin_home");

    let mut entries = Vec::new();
    let mut shas = Vec::new();
    for version in ["0.1.0", "0.2.0"] {
        let src = tmp.join(format!("src-{version}"));
        write_file(
            &src.join("loft.toml"),
            &format!(
                "[package]\nname = \"pinpkg\"\nversion = \"{version}\"\nloft = \">=0.8\"\n\n\
                 [library]\nentry = \"src/pinpkg.loft\"\n"
            ),
        );
        write_file(
            &src.join("src/pinpkg.loft"),
            &format!("pub fn id() -> text {{ return \"pinpkg-{version}\"; }}\n"),
        );
        let out = loft::package::package_create(&src, Some(&tmp)).expect("package_create");
        shas.push(out.sha256.clone());
        entries.push(format!(
            r#""{version}":{{"url":"{}","sha256":"{}","size":{},"loft":">=0.8",
               "published":"2026-08-18T00:00:00Z"}}"#,
            common::file_url(&out.tarball),
            out.sha256,
            out.size
        ));
    }
    let index = tmp.join("index.json");
    write_file(
        &index,
        &format!(
            r#"{{"schema_version":1,"packages":{{"pinpkg":{{"description":"pin probe",
               "versions":{{{}}}}}}}}}"#,
            entries.join(",")
        ),
    );

    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&common::file_url(&index));

    // The sidecar `loft pin` would have written: the older version, and the file a run
    // must leave exactly as it found it.
    let sidecar = tmp.join("s.loft.lock");
    // The real sha256 of the 0.1.0 tarball: a lockfile pins the BYTES as well as the
    // version, and reading the sidecar means that check now covers a pinned script too —
    // a wrong hash here is refused, which the cell below pins.
    let sidecar_body = format!(
        "schema_version = 1\n\n[[package]]\nname = \"pinpkg\"\nversion = \"0.1.0\"\n\
         url = \"file:///pinpkg-0.1.0.tar.gz\"\nsha256 = \"{}\"\nsource = \"registry\"\n",
        shas[0]
    );
    write_file(&sidecar, &sidecar_body);

    // Exactly what the parser hands auto-install in `PinnedScript` scope: the sidecar
    // governs (`lock_path`), a run may not declare (`skip_lockfile`), and the constraint
    // is the version that lock pins.
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        lock_path: Some(sidecar.clone()),
        skip_lockfile: true,
        ..Default::default()
    };
    let pin = loft::install::constraint_for(Some("0.1.0"), None);
    let report = loft::install::install_one("pinpkg", pin.as_deref(), &opts).expect("install_one");

    let installed: Vec<String> = report
        .installed
        .iter()
        .chain(report.skipped_cached.iter())
        .map(|(n, v)| format!("{n} {v}"))
        .collect();
    let after = fa::read_to_string(&sidecar).expect("read sidecar");
    let newest_extracted = fa::exists(home_dir.join(".loft/registry/pinpkg-0.2.0"));

    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);

    assert_eq!(
        installed,
        vec!["pinpkg 0.1.0".to_string()],
        "the sidecar pins 0.1.0 and 0.2.0 is published — the pin decides (@PLN143)"
    );
    assert!(
        !newest_extracted,
        "and 0.2.0 must not be fetched at all: a pin that installs the newest is not a pin"
    );
    assert_eq!(
        after, sidecar_body,
        "a run reads the declaration and never rewrites it"
    );
}

/// Build `name` at each of `versions` as a pure-loft package (plus `extra` manifest lines),
/// returning one index entry per version, as `"<version>":{…}` JSON members.
fn publish_versions(tmp: &Path, name: &str, versions: &[&str], extra: &str) -> Vec<String> {
    versions
        .iter()
        .map(|version| {
            let src = tmp.join(format!("src-{name}-{version}"));
            write_file(
                &src.join("loft.toml"),
                &format!(
                    "[package]\nname = \"{name}\"\nversion = \"{version}\"\nloft = \">=0.8\"\n\n\
                     [library]\nentry = \"src/{name}.loft\"\n{extra}"
                ),
            );
            write_file(
                &src.join(format!("src/{name}.loft")),
                &format!("pub fn id() -> text {{ return \"{name}-{version}\"; }}\n"),
            );
            let out = loft::package::package_create(&src, Some(tmp)).expect("package_create");
            format!(
                r#""{version}":{{"url":"{}","sha256":"{}","size":{},"loft":">=0.8",
                   "published":"2026-10-20T00:00:00Z"}}"#,
                common::file_url(&out.tarball),
                out.sha256,
                out.size
            )
        })
        .collect()
}

/// @C166 — every `use` inside one published library lands on the set its declared ranges
/// resolve to together (loft#2866).  `ta` asks `tb >=0.1.0` and `tc >=0.1.0`; tb 0.2.0 declares
/// a break, so `use tb` is held on tb 0.1.0; tc 0.1.5 is a drop-in for 0.1 in its own line but
/// needs `tb >=0.2.0`, so `use tc` takes tc 0.1.0, the newest that builds against the tb the
/// library holds.  The set is what the parser pins each `use` inside `ta` to
/// (`Parser::library_set_pin`); a parse cannot be driven here, because a `use`-driven install
/// will not read an unsigned fixture index.  Fails on a build whose API-line pick ignores the
/// versions the set keeps (`tc` 0.1.5).
#[test]
fn a_librarys_uses_land_on_the_set_its_ranges_resolve_to() {
    let tmp = tmpdir("a_librarys_uses_land_on_one_set");
    let home_dir = tmpdir("a_librarys_uses_land_on_one_set_home");
    let mut rows: Vec<(&str, String)> = Vec::new();
    for (name, version, deps, api, body) in [
        (
            "ta",
            "0.1.0",
            r#"{"tb": ">=0.1.0", "tc": ">=0.1.0"}"#,
            "",
            "use tb;\nuse tc;\npub fn id() -> text { \"{tb::id()} {tc::id()}\" }\n",
        ),
        ("tb", "0.1.0", "{}", "", ""),
        (
            "tb",
            "0.2.0",
            "{}",
            r#""api_compatible_with": "0.2.0","#,
            "",
        ),
        ("tc", "0.1.0", r#"{"tb": ">=0.1.0"}"#, "", ""),
        (
            "tc",
            "0.1.5",
            r#"{"tb": ">=0.2.0"}"#,
            r#""api_compatible_with": "0.1.0","#,
            "",
        ),
    ] {
        let src = tmp.join(format!("src-{name}-{version}"));
        let declared: Vec<String> = deps
            .trim_matches(|c| c == '{' || c == '}')
            .split(',')
            .filter(|d| !d.trim().is_empty())
            .map(|d| d.trim().replace(": ", " = "))
            .collect();
        write_file(
            &src.join("loft.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nloft = \">=0.8\"\n\n\
                 [library]\nentry = \"src/{name}.loft\"\n\n[dependencies]\n{}\n",
                declared.join("\n")
            ),
        );
        let source = if body.is_empty() {
            format!("pub fn id() -> text {{ \"{name}-{version}\" }}\n")
        } else {
            body.to_string()
        };
        write_file(&src.join(format!("src/{name}.loft")), &source);
        let out = loft::package::package_create(&src, Some(&tmp)).expect("package_create");
        rows.push((
            name,
            format!(
                r#""{version}":{{"url":"{}","sha256":"{}","size":{},"loft":">=0.8",{api}"deps":{deps},
                   "published":"2026-12-10T00:00:00Z"}}"#,
                common::file_url(&out.tarball),
                out.sha256,
                out.size
            ),
        ));
    }
    let of = |n: &str| -> Vec<String> {
        rows.iter()
            .filter(|r| r.0 == n)
            .map(|r| r.1.clone())
            .collect()
    };
    let (ta, tb, tc) = (of("ta"), of("tb"), of("tc"));
    let index = tmp.join("index.json");
    write_file(&index, &index_of(&[("ta", &ta), ("tb", &tb), ("tc", &tc)]));
    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&common::file_url(&index));
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        ..Default::default()
    };
    let set = loft::install::declared_set("ta", "0.1.0", &opts);
    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);
    let set = set.expect("ta's ranges resolve");
    assert_eq!(
        set.get("tb").map(String::as_str),
        Some("0.1.0"),
        "tb is held on its 0.1 line: {set:?}"
    );
    assert_eq!(
        set.get("tc").map(String::as_str),
        Some("0.1.0"),
        "tc 0.1.5 needs tb >=0.2.0, past the tb 0.1.0 `ta` holds, so it is not taken: {set:?}"
    );
}

fn index_of(packages: &[(&str, &[String])]) -> String {
    let body: Vec<String> = packages
        .iter()
        .map(|(n, v)| {
            format!(
                r#""{n}":{{"description":"probe","versions":{{{}}}}}"#,
                v.join(",")
            )
        })
        .collect();
    format!(
        r#"{{"schema_version":1,"packages":{{{}}}}}"#,
        body.join(",")
    )
}

/// A release published after the index was cached is reached by a `use` that needs it.
///
/// The cached index lives for an hour, and auto-install read it without asking whether a
/// `use` it could not satisfy had been published since: `script` 0.4.0 went out, and for
/// the next hour `use script;` under `script = ">=0.4"` failed with "no version satisfies"
/// — and with "the registry could not be asked", which it never tried to.
///
/// Cells, each against an index cached BEFORE the registry changed: a newer version of a
/// listed package; a package the cached index does not list at all; and the refusals — a
/// range nothing published satisfies, online (the registry WAS asked, after a refresh) and
/// offline (it was not).
#[test]
fn a_release_published_since_the_index_was_cached_is_installed() {
    let tmp = tmpdir("published_since_cached");
    let home_dir = tmpdir("published_since_cached_home");
    let old = publish_versions(&tmp, "freshpkg", &["0.1.0"], "");
    let both = publish_versions(&tmp, "freshpkg", &["0.1.0", "0.2.0"], "");
    let newcomer = publish_versions(&tmp, "newpkg", &["0.1.0"], "");
    let index = tmp.join("index.json");
    write_file(&index, &index_of(&[("freshpkg", &old)]));

    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&common::file_url(&index));
    let cached = loft::install::InstallOptions {
        allow_unsigned: true,
        skip_lockfile: true,
        ..Default::default()
    };
    // Cache the index as it was: fresh, so nothing re-fetches it by age.
    loft::install::load_index(&loft::install::InstallOptions {
        refresh: true,
        ..cached.clone()
    })
    .expect("cache the old index");
    // Then the registry moves on.
    write_file(
        &index,
        &index_of(&[("freshpkg", &both), ("newpkg", &newcomer)]),
    );

    let got =
        |r: Result<Option<loft::install::InstallReport>, loft::install::AutoInstallFailure>| {
            r.map(|o| {
                o.map(|rep| {
                    rep.installed
                        .iter()
                        .chain(rep.skipped_cached.iter())
                        .map(|(n, v)| format!("{n} {v}"))
                        .collect::<Vec<_>>()
                })
            })
        };
    let newer = got(loft::install::auto_install_if_in_catalog(
        "freshpkg",
        Some(">=0.2"),
        &cached,
        None,
    ));
    let unlisted = got(loft::install::auto_install_if_in_catalog(
        "newpkg", None, &cached, None,
    ));
    let online_refusal =
        loft::install::auto_install_if_in_catalog("freshpkg", Some(">=0.3"), &cached, None);
    let offline_refusal = loft::install::auto_install_if_in_catalog(
        "freshpkg",
        Some(">=0.3"),
        &loft::install::InstallOptions {
            offline: true,
            ..cached.clone()
        },
        None,
    );

    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);

    assert_eq!(
        newer.expect("freshpkg >=0.2"),
        Some(vec!["freshpkg 0.2.0".to_string()]),
        "0.2.0 was published after the index was cached; a `use` that needs it must reach it"
    );
    assert_eq!(
        unlisted.expect("newpkg"),
        Some(vec!["newpkg 0.1.0".to_string()]),
        "a package published after the index was cached is a registry package, not a miss"
    );
    let online = online_refusal.expect_err("nothing satisfies >=0.3");
    assert!(
        online.registry_answered,
        "online, the refusal came from a fresh index — the registry was asked: {}",
        online.message
    );
    let offline = offline_refusal.expect_err("nothing satisfies >=0.3 offline either");
    assert!(
        !offline.registry_answered,
        "offline, the registry was not asked: {}",
        offline.message
    );
}

/// `loft install` says at install that a package with a native library of its own in Rust is
/// not usable (@PLN225), and says nothing of a toolchain for a package that is loft alone.
#[test]
fn install_reports_a_refused_native_library_only_for_a_package_with_one() {
    let tmp = tmpdir("install_native_line");
    let home_dir = tmpdir("install_native_line_home");
    let pure = publish_versions(&tmp, "purepkg", &["0.1.0"], "");
    let native = publish_versions(&tmp, "nativepkg", &["0.1.0"], "native = \"nativepkg\"\n");
    let index = tmp.join("index.json");
    write_file(
        &index,
        &index_of(&[("purepkg", &pure), ("nativepkg", &native)]),
    );

    let _home = HomeGuard::set(&home_dir);
    let _reg = RegUrlGuard::set(&common::file_url(&index));
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        skip_lockfile: true,
        ..Default::default()
    };
    let pure_report = loft::install::install_one("purepkg", None, &opts).expect("purepkg");
    let native_report = loft::install::install_one("nativepkg", None, &opts).expect("nativepkg");

    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home_dir);

    assert!(
        !pure_report
            .surface
            .iter()
            .any(|l| l.contains("rustc") || l.contains("prebuilt")),
        "a pure-loft package builds nothing: {:?}",
        pure_report.surface
    );
    assert!(
        native_report
            .surface
            .iter()
            .any(|l| l.starts_with("nativepkg 0.1.0: not usable")
                && l.contains(loft::manifest::RUST_NATIVE_REFUSED)),
        "a package with its own Rust native library is reported refused: {:?}",
        native_report.surface
    );
}

// ── loft#1048 — the advisories feed goes through the same trust gate as the index ──
//
// Two holes that `install.rs` had closed for the registry index and that were never
// carried across: the feed was written to the cache BEFORE its signature was checked,
// so a refused feed outlived the run that fetched it; and `--offline` read the cache
// without verifying at all, which put the whole gate behind one flag.

/// A minimal well-formed feed, so a test that reaches parsing gets past it and one
/// that must NOT reach parsing is failing for the reason it claims.
fn advisory_feed() -> &'static str {
    r#"{
  "schema_version": 1,
  "updated": "2026-08-20T12:00:00Z",
  "retention_days": 90,
  "advisories": []
}"#
}

/// `--offline` verifies the cached feed like every other branch.
///
/// Before the fix this branch read the cache and returned it unchecked, so a feed
/// planted in `~/.loft/registry` was trusted on the word of the flag alone.  The
/// assertion is on the REFUSAL: with no `allow_unsigned`, an unverifiable signature
/// must stop the load rather than produce advisories.
#[test]
fn offline_does_not_trust_the_cached_advisory_feed_unchecked() {
    let home = tmpdir("1048-offline-verify");
    let _guard = HomeGuard::set(&home);

    let cache = home.join(".loft").join("registry");
    fa::create_dir_all(&cache).expect("cache dir");
    write_file(&cache.join("advisories.json"), advisory_feed());
    // 64 bytes that are the right SHAPE for a signature and verify against nothing.
    write_file(&cache.join("advisories.json.sig"), &"a1".repeat(32));

    let outcome =
        loft::registry_advisories::load_or_fetch(&loft::registry_advisories::LoadOptions {
            allow_unsigned: false,
            offline: true,
            refresh: false,
        });

    assert!(
        outcome.is_err(),
        "offline returned {outcome:?} for a feed whose signature does not verify — \
         the gate is behind the flag again"
    );
}

/// The offline path still serves a cached feed, so the test above is measuring the
/// signature gate and not simply a broken branch.
///
/// The signature is ABSENT here rather than wrong, and that distinction is the whole
/// reason this control works: `allow_unsigned` covers a missing or malformed
/// signature, while one that is well-formed and does not verify is `Invalid` and
/// refused whatever the flag says — the same un-bypassable verdict the index gives,
/// and what the test above relies on.
#[test]
fn offline_still_serves_the_cached_feed_when_unsigned_is_allowed() {
    let home = tmpdir("1048-offline-allowed");
    let _guard = HomeGuard::set(&home);

    let cache = home.join(".loft").join("registry");
    fa::create_dir_all(&cache).expect("cache dir");
    write_file(&cache.join("advisories.json"), advisory_feed());

    let feed = loft::registry_advisories::load_or_fetch(&loft::registry_advisories::LoadOptions {
        allow_unsigned: true,
        offline: true,
        refresh: false,
    })
    .expect("an allowed-unsigned offline load");
    assert!(feed.is_some(), "the cached feed did not come back");
}

/// A fetched feed that fails verification is not left in the cache.
///
/// Writing first and checking after is what turned a correctly refused INDEX into a
/// persistent outage: the bytes outlived the run, and every later command read them
/// against the still-valid old signature and failed the same way, with no retry able
/// to clear it.  The advisories path had the same order.  The assertion is that the
/// cache file does not exist after a refused refresh.
#[test]
fn a_refused_advisory_feed_is_not_left_in_the_cache() {
    let home = tmpdir("1048-refused-not-cached");
    let _home_guard = HomeGuard::set(&home);

    // Serve the feed from a local directory: `advisories_url` swaps the trailing
    // `index.json` for `advisories.json`, and no `.sig` beside it means the fetched
    // signature is empty — unverifiable, which is the point.
    let served = tmpdir("1048-served");
    fa::create_dir_all(&served).expect("served dir");
    write_file(&served.join("advisories.json"), advisory_feed());
    let url = common::file_url(&served.join("index.json"));
    let _url_guard = RegUrlGuard::set(&url);

    let cache = home.join(".loft").join("registry");
    let cached_feed = cache.join("advisories.json");

    let outcome =
        loft::registry_advisories::load_or_fetch(&loft::registry_advisories::LoadOptions {
            allow_unsigned: false,
            offline: false,
            refresh: true,
        });

    assert!(
        outcome.is_err(),
        "the refresh returned {outcome:?} for an unverifiable feed"
    );
    assert!(
        !fa::exists(&cached_feed),
        "a refused feed was written to {} — it will be read by the next run",
        cached_feed.display()
    );
}

/// @PLN199 G2c + G3 — the release builds the published libraries' artifacts with the loft it
/// ships, its registry row names them, and a user of that loft runs them compiled with no
/// `rustc`; an artifact another loft built is never fetched.
///
/// The producer is the release job's own chain: `scripts/release-lib-artifacts.sh` over a
/// registry holding `calc` and the `base` it uses, then `gen-toolchain-entry.py --artifacts`
/// for the release row.  The consumer installs `calc` into its own home and runs a program
/// with `rustc` hidden from `PATH`: `tri(10)` = 0+1+…+9 = 45, plus `base::one()` = 46.  It
/// installs twice — first under an index whose row names another loft (nothing fetched, the
/// run interprets and says so: the control), then under the real row, with both packages
/// already installed, as after an upgrade of loft (both artifacts fetched, the run compiled).
#[test]
fn a_released_library_artifact_runs_compiled_without_rustc() {
    if loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skip: no cc to build the producer's units with");
        return;
    }
    let has_tomllib = ["python3.13", "python3.12", "python3.11", "python3"]
        .iter()
        .any(|p| {
            loft::platform::process::harness_command(p)
                .args(["-c", "import tomllib"])
                .output()
                .is_ok_and(|o| o.status.success())
        });
    if !has_tomllib {
        eprintln!("skip: the release job's matrix reader needs Python 3.11+");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let loft_bin = env!("CARGO_BIN_EXE_loft");
    let tmp = tmpdir("g2c_artifact");
    // The consumer's runs must find no toolchain; a machine where one is still reachable
    // under that environment (a distribution's own `rustc` in `/usr/bin`) cannot run them.
    let probe_home = tmp.join("probe_home");
    fa::create_dir_all(&probe_home).unwrap();
    let reachable =
        without_rust_toolchain(&mut loft::platform::process::harness_command("/bin/sh"))
            .args(["-c", "rustc --version"])
            .current_dir(&probe_home)
            .env("HOME", &probe_home)
            .output()
            .is_ok_and(|o| o.status.success());
    if reachable {
        eprintln!(
            "skip: a rustc answers on /usr/bin:/bin, so the no-toolchain runs cannot be staged"
        );
        let _ = fa::remove_dir_all(&tmp);
        return;
    }
    let package = |name: &str, version: &str, deps: &str, body: &str| {
        let src = tmp.join("src").join(name);
        write_file(
            &src.join("loft.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nloft = \">=0.8\"\n\n\
                 [library]\nentry = \"src/{name}.loft\"\n{deps}"
            ),
        );
        write_file(&src.join(format!("src/{name}.loft")), body);
        loft::package::package_create(&src, Some(&tmp)).expect("package_create")
    };
    let base = package("base", "0.1.0", "", "pub fn one() -> integer { 1 }\n");
    let calc = package(
        "calc",
        "0.2.0",
        "\n[dependencies]\nbase = \"^0.1\"\n",
        "use base;\n\npub fn tri(n: integer) -> integer {\n  t = base::one();\n  \
         for i in 0..n { t += i; }\n  t\n}\n",
    );
    let row = |t: &loft::package::PackageOutput, version: &str, deps: &str| {
        format!(
            r#"{{"description":"probe package","versions":{{"{version}":{{"url":"{}",
                "sha256":"{}","size":{},"loft":">=0.8","deps":{{{deps}}},
                "published":"2026-10-22T00:00:00Z"}}}}}}"#,
            common::file_url(&t.tarball),
            t.sha256,
            t.size
        )
    };
    let libraries = format!(
        r#""base":{},"calc":{}"#,
        row(&base, "0.1.0", ""),
        row(&calc, "0.2.0", r#""base":"^0.1""#)
    );
    let index_of = |name: &str, packages: &str| -> PathBuf {
        let path = tmp.join(format!("{name}.json"));
        write_file(
            &path,
            &format!(
                r#"{{"schema_version":1,"updated":"2026-10-22T00:00:00Z","packages":{{{packages}}}}}"#
            ),
        );
        path
    };

    // The producer: the release job's step, then its entry.
    let lib_index = index_of("libraries", &libraries);
    let leg = tmp.join("dist-lib");
    // `bash_program`: the release's Windows leg runs this script under Git Bash, and a bare
    // `bash` on a Windows runner is the WSL launcher, which runs nothing.
    let produced = loft::platform::process::harness_command(loft::platform::bash_program())
        .arg(root.join("scripts/release-lib-artifacts.sh"))
        .arg("--loft")
        .arg(loft_bin)
        .arg("--out")
        .arg(&leg)
        .arg("--index")
        .arg(&lib_index)
        .arg("--registry")
        .arg(common::file_url(&lib_index))
        .arg("--allow-unsigned")
        .output()
        .expect("run release-lib-artifacts.sh");
    let said = String::from_utf8_lossy(&produced.stdout).into_owned();
    assert!(
        produced.status.success()
            && said.contains("ok  calc 0.2.0")
            && said.contains("ok  base 0.1.0"),
        "the release job did not build both artifacts:\n{said}\n{}",
        String::from_utf8_lossy(&produced.stderr)
    );
    let version = loft::manifest::LOFT_RUNNING_VERSION;
    let zips = tmp.join("release");
    fa::create_dir_all(&zips).unwrap();
    fa::write(zips.join(format!("loft-{version}-src.zip")), b"source").unwrap();
    for triple in loft::self_update::PUBLISHED_TRIPLES {
        let zip = zips.join(format!("loft-{version}-{triple}.zip"));
        let made = loft::platform::process::harness_command("python3")
            .args([
                "-c",
                "import zipfile,sys\nz=zipfile.ZipFile(sys.argv[1],'w')\n\
                 z.writestr('x/SHA256SUMS','')\nz.close()\n",
            ])
            .arg(&zip)
            .output()
            .expect("build a stand-in bundle");
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
    }
    let entry = loft::platform::process::harness_command("python3")
        .arg(root.join("scripts/gen-toolchain-entry.py"))
        .args(["--version", version, "--published", "2026-10-22T00:00:00Z"])
        .arg("--dir")
        .arg(&zips)
        .arg("--artifacts")
        .arg(&leg)
        .current_dir(&root)
        .output()
        .expect("run gen-toolchain-entry.py");
    assert!(
        entry.status.success(),
        "gen-toolchain-entry.py --artifacts: {}",
        String::from_utf8_lossy(&entry.stderr)
    );
    // The entry names the release's asset URLs; here the files are served from the leg.
    let release_base = format!("https://github.com/loft-lang/loft/releases/download/v{version}");
    let entry =
        String::from_utf8_lossy(&entry.stdout).replace(&release_base, &common::file_url(&leg));
    let loft_row = entry
        .trim()
        .strip_prefix('{')
        .and_then(|e| e.strip_suffix('}'))
        .expect("the entry is one object")
        .to_string();
    assert!(
        loft_row.contains("\"calc@0.2.0\"") && loft_row.contains("\"base@0.1.0\""),
        "the release row does not name both artifacts:\n{loft_row}"
    );
    let exe = String::from_utf8_lossy(
        &loft::platform::process::harness_command(loft_bin)
            .args(["build-native", "--identity"])
            .output()
            .expect("loft build-native --identity")
            .stdout,
    )
    .lines()
    .find_map(|l| l.strip_prefix("loft_exe_id: ").map(str::to_string))
    .expect("build-native --identity names the loft");
    let foreign = loft_row.replace(
        &format!("\"loft_exe_id\": \"{exe}\""),
        &format!(
            "\"loft_exe_id\": \"{}\"",
            exe.parse::<u64>().map_or(1, |e| e ^ 1)
        ),
    );
    assert_ne!(foreign, loft_row, "the row names no loft_exe_id to replace");

    // The consumer.
    let home = tmpdir("g2c_artifact_home");
    let project = home.join("project");
    write_file(
        &project.join("loft.toml"),
        "[package]\nname = \"consumer\"\nversion = \"0.0.0\"\n\n[dependencies]\ncalc = \"=0.2.0\"\n",
    );
    write_file(
        &project.join("src/main.loft"),
        "use calc;\nfn main() { println(\"{calc::tri(10)}\"); }\n",
    );
    let install = |index: &Path| {
        let out = loft::platform::process::harness_command(loft_bin)
            .args(["install", "--refresh", "--allow-unsigned"])
            .current_dir(&project)
            .env("HOME", &home)
            .env("LOFT_HOME", &home)
            .env("LOFT_REGISTRY_URL", common::file_url(index))
            .output()
            .expect("run loft install");
        assert!(
            out.status.success(),
            "loft install:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let artifacts = || -> usize {
        ["base-0.1.0", "calc-0.2.0"]
            .iter()
            .filter(|p| {
                fa::read_dir(home.join(".loft/registry").join(p).join("native-auto"))
                    .ok()
                    .into_iter()
                    .flatten()
                    .any(|e| e.file_name().unwrap_or_default().contains("loft_auto_"))
            })
            .count()
    };
    let run = || -> (bool, String, String) {
        let out = without_rust_toolchain(&mut loft::platform::process::harness_command(loft_bin))
            .args(["--interpret", "src/main.loft"])
            .current_dir(&project)
            .env("HOME", &home)
            .env("LOFT_HOME", &home)
            // The empty HOME is what leaves rustup without a toolchain, so nothing may
            // point it elsewhere: `cargo test` run through the rustup proxy hands its
            // children RUSTUP_HOME / RUSTUP_TOOLCHAIN, and a rustup that installs a
            // toolchain on first use (1.29) downloaded the whole stable one into the empty
            // HOME — either way the control compiled and "install a C compiler" did not hold.
            .env_remove("RUSTUP_HOME")
            .env_remove("RUSTUP_TOOLCHAIN")
            .env("RUSTUP_AUTO_INSTALL", "0")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TRACE_NATIVE_GATE", "1")
            .output()
            .expect("run the program");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // Another loft's release row: nothing is fetched, and the run says it interprets.
    install(&index_of("foreign", &format!("{libraries},{foreign}")));
    assert_eq!(
        artifacts(),
        0,
        "an artifact built by another loft was fetched"
    );
    let (ok, out, err) = run();
    assert!(
        ok && out == "46",
        "interpreted, tri(10) = 46:\n{out}\n{err}"
    );
    assert!(
        err.contains("no compiled unit for this loft"),
        "CONTROL FAILED: without the artifacts the run did not report interpreting:\n{err}"
    );

    // This loft's row, both packages already installed: both artifacts arrive, and the
    // same run is compiled.
    install(&index_of("released", &format!("{libraries},{loft_row}")));
    assert_eq!(artifacts(), 2, "the release's artifacts were not fetched");
    let (ok, out, err) = run();
    assert!(
        ok && out == "46",
        "tri(10) = 46 with no rustc:\n{out}\n{err}"
    );
    assert!(
        !err.contains("no compiled unit for this loft"),
        "the run fell back for want of a compiler instead of adopting the fetched units:\n{err}"
    );

    // A fresh install under the real row: every artifact is newer than every source it was
    // built from, a dependency's included, so the first run is compiled.
    let fresh_home = tmpdir("g2c_artifact_fresh");
    let fresh = |run_home: &Path| {
        let project = run_home.join("project");
        fa::create_dir_all(project.join("src")).unwrap();
        fa::copy(home.join("project/loft.toml"), project.join("loft.toml")).unwrap();
        fa::copy(
            home.join("project/src/main.loft"),
            project.join("src/main.loft"),
        )
        .unwrap();
        let installed = loft::platform::process::harness_command(loft_bin)
            .args(["install", "--refresh", "--allow-unsigned"])
            .current_dir(&project)
            .env("HOME", run_home)
            .env("LOFT_HOME", run_home)
            .env(
                "LOFT_REGISTRY_URL",
                common::file_url(&tmp.join("released.json")),
            )
            .output()
            .expect("run loft install");
        assert!(
            installed.status.success(),
            "{}",
            String::from_utf8_lossy(&installed.stderr)
        );
        without_rust_toolchain(&mut loft::platform::process::harness_command(loft_bin))
            .args(["--interpret", "src/main.loft"])
            .current_dir(&project)
            .env("HOME", run_home)
            .env("LOFT_HOME", run_home)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_TRACE_NATIVE_GATE", "1")
            .output()
            .expect("run the program")
    };
    let out = fresh(&fresh_home);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success()
            && String::from_utf8_lossy(&out.stdout).trim() == "46"
            && !err.contains("no compiled unit for this loft"),
        "a fresh install did not run compiled:\n{err}"
    );
    let _ = fa::remove_dir_all(&fresh_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home);
}

// ── `loft bundle import`: nothing in a bundle is trusted for having arrived ──────────────
//
// A bundle travels by hand, so its index must verify before it is written into the cache,
// and each tarball must be packed as `<pkg>-<ver>/` — one packed without that directory
// unpacked straight into the cache root, beside the index, the advisory feed and every other
// package, and could replace any of them.

/// A gzipped tarball of `files` (path, contents).
fn tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    for (path, body) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, path, body.as_bytes()).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

/// A bundle directory holding an UNSIGNED index that names `demo 1.0.0` with the tarball's
/// hash, and that tarball.
fn unsigned_bundle(dir: &Path, tarball: &[u8]) {
    use sha2::Digest as _;
    let sha = format!("{:x}", sha2::Sha256::digest(tarball));
    let index = format!(
        r#"{{"schema_version": 1, "updated": "2026-11-21T00:00:00Z", "packages": {{"demo": {{"versions": {{"1.0.0": {{"url": "https://example.invalid/demo-1.0.0.tar.gz", "sha256": "{sha}", "size": {size}, "loft": ">=2026.1.0", "published": "2026-11-21T00:00:00Z"}}}}}}}}}}"#,
        size = tarball.len()
    );
    fa::create_dir_all(dir.join("packages")).unwrap();
    fa::write(dir.join("index.json"), index).unwrap();
    fa::write(dir.join("packages").join("demo-1.0.0.tar.gz"), tarball).unwrap();
}

fn bundle_import(home: &Path, args: &[&str]) -> std::process::Output {
    loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("bundle")
        .arg("import")
        .args(args)
        .env("HOME", home)
        .env("LOFT_HOME", home)
        .output()
        .expect("run loft bundle import")
}

// Guards the finding written up in doc/security/2026-11-bundle-import-verification.md.
#[test]
fn bundle_import_refuses_an_unsigned_index() {
    let tmp = tmpdir("bundle_unsigned");
    let bundle = tmp.join("bundle");
    unsigned_bundle(
        &bundle,
        &tar_gz(&[("demo-1.0.0/loft.toml", "[package]\nname = \"demo\"\n")]),
    );
    let home = tmp.join("home");
    let out = bundle_import(&home, &[bundle.to_str().unwrap()]);
    assert!(
        !out.status.success(),
        "an unsigned index is refused without --allow-unsigned"
    );
    let cache = home.join(".loft").join("registry");
    assert!(
        !fa::exists(cache.join("index.json")),
        "and nothing reached the cache"
    );
    assert!(
        !fa::exists(cache.join("demo-1.0.0")),
        "not the package either"
    );
    let ok = bundle_import(&home, &["--allow-unsigned", bundle.to_str().unwrap()]);
    assert!(
        ok.status.success(),
        "with --allow-unsigned it imports: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(
        fa::exists(cache.join("demo-1.0.0").join("loft.toml")),
        "the package is placed"
    );
    let _ = fa::remove_dir_all(&tmp);
}

// Guards the finding written up in doc/security/2026-11-bundle-import-verification.md.
// Guards the finding written up in doc/security/2026-11-tarball-root-directory-containment.md.
#[test]
fn bundle_import_refuses_a_tarball_without_its_directory() {
    let tmp = tmpdir("bundle_flat");
    let bundle = tmp.join("bundle");
    // Packed flat: its files would land in the cache root, one of them over the feed.
    unsigned_bundle(
        &bundle,
        &tar_gz(&[
            ("loft.toml", "[package]\nname = \"demo\"\n"),
            ("advisories.json", "{}"),
        ]),
    );
    let home = tmp.join("home");
    let out = bundle_import(&home, &["--allow-unsigned", bundle.to_str().unwrap()]);
    assert!(
        !out.status.success(),
        "a tarball not packed as demo-1.0.0/ is refused"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("not packed as demo-1.0.0/loft.toml"),
        "for that reason: {err}"
    );
    let cache = home.join(".loft").join("registry");
    assert!(
        !fa::exists(cache.join("advisories.json")),
        "nothing landed in the cache root"
    );
    assert!(
        !fa::exists(cache.join("loft.toml")),
        "not its manifest either"
    );
    let _ = fa::remove_dir_all(&tmp);
}

// Guards the finding written up in doc/security/2026-11-registry-sibling-commands-strict.md.
// `loft pin`, like `loft install`, holds the index to its signature: it writes the versions
// and hashes the index names into a lockfile that later runs install from.  An index with no
// signature is read only with `--allow-unsigned`.
#[test]
fn pin_refuses_an_unsigned_index_without_the_flag() {
    let tmp = tmpdir("pin_unsigned");
    let index = tmp.join("index.json");
    fa::write(
        &index,
        r#"{"schema_version": 1, "updated": "2026-11-21T00:00:00Z", "packages": {}}"#,
    )
    .unwrap();
    let url = format!("file://{}", index.display().to_string().replace('\\', "/"));
    let script = tmp.join("app.loft");
    fa::write(&script, "use demo;\nfn main() { println(\"hi\"); }\n").unwrap();
    let home = tmp.join("home");
    let pin = |extra: &[&str]| {
        loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg("pin")
            .args(extra)
            .arg(&script)
            .env("HOME", &home)
            .env("LOFT_HOME", &home)
            .env("LOFT_REGISTRY_URL", &url)
            .env_remove("LOFT_OFFLINE")
            .output()
            .expect("run loft pin")
    };
    let strict = pin(&[]);
    let err = String::from_utf8_lossy(&strict.stderr);
    assert!(
        !strict.status.success(),
        "an unsigned index is refused: {err}"
    );
    assert!(
        err.contains("--allow-unsigned"),
        "and the refusal names the waiver: {err}"
    );
    // With the waiver the index is read, and pin goes on to the script (whose `demo` the
    // empty index does not list).
    let waived = pin(&["--allow-unsigned"]);
    let err = String::from_utf8_lossy(&waived.stderr);
    assert!(
        !err.contains("pass --allow-unsigned"),
        "with --allow-unsigned the index is read: {err}"
    );
    assert!(
        err.contains("no registry libraries"),
        "and the script is what pin answers about: {err}"
    );
    let _ = fa::remove_dir_all(&tmp);
}

// Guards the finding written up in doc/security/2026-11-binary-artifact-verify-before-write.md.
// A download is checked against the index's hash while it is still in memory: one that does
// not match never exists at its destination, where the next run would load a prebuilt
// library from.  The check used to come after the write, and a kill between the two left the
// unchecked file in place.
#[test]
fn a_download_that_fails_its_hash_never_reaches_its_destination() {
    use sha2::Digest as _;
    let tmp = tmpdir("download_verified");
    let src = tmp.join("libdemo.so");
    fa::write(&src, b"not the library the index names").unwrap();
    let url = format!("file://{}", src.display().to_string().replace('\\', "/"));
    let dest = tmp.join("prebuilt").join("libdemo.so");
    let wrong = format!("{:x}", sha2::Sha256::digest(b"the library the index names"));
    let r = loft::registry_index::download_verified(&url, &wrong, &dest);
    assert!(r.is_err(), "a mismatch is refused");
    assert!(
        !fa::exists(&dest),
        "and nothing was written where it would be loaded from"
    );
    let right = format!(
        "{:x}",
        sha2::Sha256::digest(b"not the library the index names")
    );
    loft::registry_index::download_verified(&url, &right, &dest).expect("a match is placed");
    assert!(fa::exists(&dest), "a match lands at its destination");
    let _ = fa::remove_dir_all(&tmp);
}

// Guards the finding written up in doc/security/2026-11-registry-feed-rollback-and-freshness.md.
// A signature proves who wrote an index, not when: a validly signed but OLDER index served
// again would roll the cache back to fewer yanks and older hashes.  It is refused against
// the verified copy already cached; a newer one, or one without a stamp, is not.
#[test]
fn an_index_older_than_the_cached_one_is_refused() {
    use loft::registry_index::{rollback_refusal, updated_stamp};
    let old = br#"{"schema_version": 1, "updated": "2026-10-01T00:00:00Z", "packages": {}}"#;
    let new = br#"{"schema_version":1,"updated" : "2026-11-21T00:00:00Z","packages":{}}"#;
    let none = br#"{"schema_version": 1, "packages": {}}"#;
    assert_eq!(
        updated_stamp(new),
        "2026-11-21T00:00:00Z",
        "the stamp is read with any spacing"
    );
    assert!(
        rollback_refusal("index", old, new).is_some(),
        "older than the cache: refused"
    );
    assert!(
        rollback_refusal("index", new, old).is_none(),
        "newer: taken"
    );
    assert!(
        rollback_refusal("index", new, new).is_none(),
        "the same: taken"
    );
    assert!(
        rollback_refusal("index", none, new).is_none(),
        "no stamp: nothing to compare"
    );
}

// ── The advisories an install relies on ────────────────────────────
//
// A signature proves who wrote a feed, not that it is the latest: an old signed feed served
// again, or a feed kept from arriving, would let a release an advisory names be installed.
// The cells below hold the install to the feed it already has, to the seed its loft bundle
// carries, and to the age of the copy in use.  Every feed here is unsigned, read with
// `allow_unsigned`: no test can sign with the registry's keys.
//
// @falsified-at: d57c5b799 — by hand, one part switched off at a time: the feed loader
// dropping the verified copy on a refused fetch fails the replayed cell; an install reading an
// error as no feed fails the unreadable cell; no seed fails the blocked and month cells; ages
// read from the files' mtime fail the month cell; a seed and an import written over a newer
// copy (both forward-only checks off) fail the never-back cell.

/// Atomically swap `LOFT_REGISTRY_SEED`.
struct SeedGuard {
    prev: Option<String>,
    /// As in [`HomeGuard`].
    _lock: std::sync::MutexGuard<'static, ()>,
}
static SEED_LOCK: Mutex<()> = Mutex::new(());

impl SeedGuard {
    fn set(dir: Option<&Path>) -> Self {
        let lock = SEED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = env::var("LOFT_REGISTRY_SEED").ok();
        unsafe {
            match dir {
                Some(d) => env::set_var("LOFT_REGISTRY_SEED", d),
                None => env::remove_var("LOFT_REGISTRY_SEED"),
            }
        }
        Self { prev, _lock: lock }
    }
}

impl Drop for SeedGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.prev {
                Some(p) => env::set_var("LOFT_REGISTRY_SEED", p),
                None => env::remove_var("LOFT_REGISTRY_SEED"),
            }
        }
    }
}

/// A feed of `updated`; with `affected`, one `security_critical` advisory `LOFT-TEST-0035`
/// on `ax` in that range, fixed in 0.1.1.
fn feed_of(updated: &str, affected: Option<&str>) -> String {
    let advisories = affected.map_or(String::new(), |range| {
        format!(
            r#"{{"id": "LOFT-TEST-0035",
              "packages": [{{"name": "ax", "affected": "{range}", "fixed_in": "0.1.1"}}],
              "severity": "security_critical", "summary": "a test vulnerability",
              "published": "{updated}", "references": []}}"#
        )
    });
    format!(
        r#"{{"schema_version": 1, "updated": "{updated}", "retention_days": 90,
            "advisories": [{advisories}]}}"#
    )
}

/// A fixture registry serving `ax` 0.1.0 and 0.1.1, and `/advisories.json` as `feed` says:
/// `Some(bytes)` served, `None` absent (a 404).
fn ax_registry(tmp: &Path, feed: Option<&[u8]>) -> FixtureServer {
    let entries = publish_versions(tmp, "ax", &["0.1.0", "0.1.1"], "");
    let mut files = HashMap::new();
    files.insert(
        "/index.json".to_string(),
        index_of(&[("ax", &entries)]).into_bytes(),
    );
    if let Some(f) = feed {
        files.insert("/advisories.json".to_string(), f.to_vec());
    }
    FixtureServer::new(files)
}

fn unsigned_install_opts(allow_stale: bool) -> loft::install::InstallOptions {
    loft::install::InstallOptions {
        allow_unsigned: true,
        refresh: true,
        allow_stale,
        skip_lockfile: true,
        ..Default::default()
    }
}

/// A seed directory for the registry at `index_url`: its advisory feed `feed`, read
/// `days_ago` days ago.
fn seed_dir(dir: &Path, index_url: &str, feed: &str, days_ago: u64) {
    write_file(&dir.join("source"), index_url);
    write_file(&dir.join("advisories.json"), feed);
    let at = loft::registry_cache::now_secs() - days_ago * 86_400;
    write_file(&dir.join("verified_at"), &at.to_string());
}

/// The cache's feed: `feed`, last known current `days_ago` days ago.
fn cached_feed(home: &Path, feed: &str, days_ago: u64) -> PathBuf {
    let path = home.join(".loft").join("registry").join("advisories.json");
    write_file(&path, feed);
    loft::registry_cache::stamp(&path, loft::registry_cache::now_secs() - days_ago * 86_400);
    path
}

// Guards the finding written up in doc/security/2026-11-registry-feed-rollback-and-freshness.md.
/// An older signed feed served again does not hide the advisory the newer feed already here
/// names: the install is refused, and the cache keeps the newer feed.  Fails on a build whose
/// install reads a refused fetch as no feed (`let Ok(Some(feed)) = … else { return Ok(()) }`).
#[test]
fn a_replayed_older_feed_does_not_hide_the_advisory_already_here() {
    let tmp = tmpdir("replayed_older_feed");
    let home = tmpdir("replayed_older_feed_home");
    let newer = feed_of("2026-11-16T00:00:00Z", Some("<0.1.1"));
    let older = feed_of("2026-11-01T00:00:00Z", None);
    let server = ax_registry(&tmp, Some(older.as_bytes()));
    let _home = HomeGuard::set(&home);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));
    let _seed = SeedGuard::set(None);
    // Two days old, so the install asks the registry for a fresh one.
    let cache = cached_feed(&home, &newer, 2);
    let refused = loft::install::install_one("ax", Some("0.1.0"), &unsigned_install_opts(false));
    let kept = fa::read_to_string(&cache).unwrap_or_default();
    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home);
    let why = refused.expect_err("the release the cached feed names is refused");
    assert!(why.contains("LOFT-TEST-0035"), "by that advisory: {why}");
    assert_eq!(kept, newer, "the cache keeps the newer feed");
}

// Guards the finding written up in doc/security/2026-11-registry-feed-rollback-and-freshness.md.
/// A machine with no cache, whose feed request is answered `404`, reads the feed its loft
/// bundle carries: the release it names is refused.  Without a seed, a registry of one's own
/// that answers `404` publishes no feed and the install goes on (the control).  Fails on a
/// build with no seed (the install reads a 404 as no advisories).
#[test]
fn a_blocked_feed_on_a_fresh_machine_reads_the_seed() {
    let tmp = tmpdir("blocked_feed_seed");
    let server = ax_registry(&tmp, None);
    let url = server.url_for("/index.json");
    let seed = tmp.join("seed");
    seed_dir(
        &seed,
        &url,
        &feed_of("2026-11-20T00:00:00Z", Some("<0.1.1")),
        0,
    );
    // The guards in the order every test takes them: home, registry, seed.
    let install = |home: &Path, seed: Option<&Path>| {
        let _home = HomeGuard::set(home);
        let _reg = RegUrlGuard::set(&url);
        let _seed = SeedGuard::set(seed);
        loft::install::install_one("ax", Some("0.1.0"), &unsigned_install_opts(false))
    };
    let with_seed = tmpdir("blocked_feed_seed_home");
    let refused = install(&with_seed, Some(&seed));
    let without = tmpdir("blocked_feed_no_seed_home");
    let installed = install(&without, None);
    for d in [&tmp, &with_seed, &without] {
        let _ = fa::remove_dir_all(d);
    }
    let why = refused.expect_err("the seed's advisory refuses the release");
    assert!(why.contains("LOFT-TEST-0035"), "by that advisory: {why}");
    installed.expect("a registry of one's own with no feed and no seed installs");
}

// Guards the finding written up in doc/security/2026-11-registry-feed-rollback-and-freshness.md.
/// A feed request that gets no usable answer (a `500`), with nothing cached and no seed,
/// stops the install: no install runs without the advisories.  Fails on a build that reads a
/// failed fetch as no feed.
#[test]
fn a_feed_that_cannot_be_read_stops_the_install() {
    let tmp = tmpdir("feed_cannot_be_read");
    let home = tmpdir("feed_cannot_be_read_home");
    let server = ax_registry(&tmp, Some(SERVER_ERROR));
    let _home = HomeGuard::set(&home);
    let _reg = RegUrlGuard::set(&server.url_for("/index.json"));
    let _seed = SeedGuard::set(None);
    let outcome = loft::install::install_one("ax", Some("0.1.1"), &unsigned_install_opts(false));
    let extracted = fa::exists(home.join(".loft").join("registry").join("ax-0.1.1"));
    drop(_reg);
    drop(_home);
    let _ = fa::remove_dir_all(&tmp);
    let _ = fa::remove_dir_all(&home);
    let why = outcome.expect_err("an unreadable feed stops the install");
    assert!(
        why.contains("advisory feed could not be read")
            && why.contains("nothing is installed without the advisories"),
        "and says why: {why}"
    );
    assert!(!extracted, "nothing was extracted");
}

// Guards the finding written up in doc/security/2026-11-registry-feed-rollback-and-freshness.md.
/// The copy in use is as old as the moment it was last read from the registry, not as the
/// moment it was copied: a seed read 31 days ago, freshly placed, refuses the install when
/// the registry cannot be reached, and `--allow-stale` lets it through.  Eight days old, it
/// installs (with a warning).  Fails on a build that ages the cache by its files' mtime.
#[test]
fn a_seed_read_a_month_ago_is_too_old_to_install_with() {
    let tmp = tmpdir("seed_too_old");
    let server = ax_registry(&tmp, None);
    let url = server.url_for("/index.json");
    let install = |days: u64, allow_stale: bool| {
        let seed = tmp.join(format!("seed-{days}"));
        seed_dir(&seed, &url, &feed_of("2026-10-20T00:00:00Z", None), days);
        let home = tmp.join(format!("home-{days}-{allow_stale}"));
        fa::create_dir_all(&home).unwrap();
        let _home = HomeGuard::set(&home);
        let _reg = RegUrlGuard::set(&url);
        let _seed = SeedGuard::set(Some(&seed));
        loft::install::install_one("ax", Some("0.1.1"), &unsigned_install_opts(allow_stale))
    };
    let month = install(31, false);
    let waived = install(31, true);
    let week = install(8, false);
    let _ = fa::remove_dir_all(&tmp);
    let why = month.expect_err("a feed read 31 days ago is refused");
    assert!(
        why.contains("31 days ago") && why.contains("--allow-stale"),
        "naming its age and the waiver: {why}"
    );
    waived.expect("--allow-stale installs with it");
    week.expect("eight days old installs");
}

// Guards the finding written up in doc/security/2026-11-registry-feed-rollback-and-freshness.md.
/// A registry feed signed long ago and served again is as old as its signature, however
/// recently it was read: the registry's own feed of 2026-11-20 (`tests/fixtures/
/// registry_replayed_feed/`, signed by the registry key), replayed by a fixture registry and
/// read in this very install, is reported as signed that many days ago.  The same copy with its
/// signature taken away is an unsigned registry's, whose `updated` promises nothing: it is as
/// old as its read.  Fails on a build that ages the copy in use from when it was last read.
///
/// @falsified-at: d11cddeecc — with `current_since`'s signed arm switched off the install
/// prints no signed age, and the test fails.
#[test]
fn a_replayed_signed_feed_is_as_old_as_its_signature() {
    use loft::registry_cache::{Since, current_age, rfc3339_secs};
    use loft::registry_signing::Purpose;
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/registry_replayed_feed");
    let feed = fa::read(fixture.join("advisories.json")).expect("the replayed feed");
    let sig = fa::read(fixture.join("advisories.json.sig")).expect("its signature");
    let signed_at = rfc3339_secs("2026-11-20T21:30:00Z").unwrap();
    let days = (loft::registry_cache::now_secs() - signed_at) / 86_400;

    let tmp = tmpdir("replayed_signed_feed");
    let home = tmp.join("home");
    let scratch = tmp.join("tmp");
    fa::create_dir_all(&scratch).unwrap();
    let entries = publish_versions(&tmp, "ax", &["0.1.0", "0.1.1"], "");
    let mut files = HashMap::new();
    files.insert(
        "/index.json".to_string(),
        index_of(&[("ax", &entries)]).into_bytes(),
    );
    files.insert("/advisories.json".to_string(), feed.clone());
    files.insert("/advisories.json.sig".to_string(), sig.clone());
    let server = FixtureServer::new(files);
    // `--allow-stale`: from 30 days on the install would stop instead; the line is the same.
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(["install", "ax", "--allow-unsigned", "--allow-stale"])
        .current_dir(&tmp)
        .env("HOME", &home)
        .env("LOFT_HOME", &home)
        .env("TMPDIR", &scratch)
        .env("XDG_CACHE_HOME", tmp.join("cache"))
        .env("LOFT_REGISTRY_URL", server.url_for("/index.json"))
        .env("LOFT_REGISTRY_SEED", tmp.join("no-seed"))
        .env_remove("LOFT_OFFLINE")
        .output()
        .expect("run loft install");
    drop(server);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    let cached = home.join(".loft").join("registry").join("advisories.json");
    let signed = {
        let _home = HomeGuard::set(&home);
        current_age(&cached, Purpose::Advisories)
    };
    // The control: the same copy, read just now, with no signature beside it.
    let bare = tmp.join("bare").join("advisories.json");
    write_file(&bare, &String::from_utf8_lossy(&feed));
    loft::registry_cache::stamp(&bare, loft::registry_cache::now_secs());
    let unsigned = current_age(&bare, Purpose::Advisories);
    let _ = fa::remove_dir_all(&tmp);

    assert!(
        out.status.success(),
        "the install goes on with --allow-stale: {err}"
    );
    assert!(
        err.contains("advisory feed in use was signed by the registry")
            && (err.contains(&format!("{days} days ago"))
                || err.contains(&format!("{} days ago", days + 1))),
        "and says the feed it just read was signed {days} days ago: {err}"
    );
    let (age, since) = signed.expect("the feed is cached");
    assert_eq!(
        since,
        Since::Signed,
        "the cached copy verifies, so its signature dates it"
    );
    assert!(age / 86_400 >= days, "{age} s, signed {days} days ago");
    let (age, since) = unsigned.expect("the bare copy is there");
    assert_eq!(since, Since::Read, "an unsigned copy is dated by its read");
    assert!(age < 3600, "read just now: {age} s");
}

// Guards the finding written up in doc/security/2026-11-registry-feed-rollback-and-freshness.md.
/// The cache only moves forward, whatever brings the copy: a seed older than the cached
/// feed leaves it standing, and `loft bundle import` of a bundle whose index is older than
/// the cached one imports nothing.  Fails on a build whose seed or import writes over a
/// newer copy.
#[test]
fn a_seed_or_a_bundle_never_moves_the_cache_back() {
    let tmp = tmpdir("never_back");
    let home = tmp.join("home");
    // The seed: an older feed than the cache's, for a registry that is never reached.
    let url = common::file_url(&tmp.join("absent").join("index.json"));
    let seed = tmp.join("seed");
    let older = feed_of("2026-11-01T00:00:00Z", None);
    let newer = feed_of("2026-11-16T00:00:00Z", Some("<0.1.1"));
    seed_dir(&seed, &url, &older, 0);
    let cache = cached_feed(&home, &newer, 2);
    let loaded = {
        let _home = HomeGuard::set(&home);
        let _reg = RegUrlGuard::set(&url);
        let _seed = SeedGuard::set(Some(&seed));
        loft::registry_advisories::load_or_fetch(&loft::registry_advisories::LoadOptions {
            allow_unsigned: true,
            offline: true,
            refresh: false,
        })
    };
    let feed_kept = fa::read_to_string(&cache).unwrap_or_default();

    // The bundle: an index of 2026-11-21 against a cached one of 2026-11-25.
    let bundle = tmp.join("bundle");
    unsigned_bundle(
        &bundle,
        &tar_gz(&[("demo-1.0.0/loft.toml", "[package]\nname = \"demo\"\n")]),
    );
    let cached_index = home.join(".loft").join("registry").join("index.json");
    let newer_index = r#"{"schema_version": 1, "updated": "2026-11-25T00:00:00Z", "packages": {}}"#;
    write_file(&cached_index, newer_index);
    let out = bundle_import(&home, &["--allow-unsigned", bundle.to_str().unwrap()]);
    let index_kept = fa::read_to_string(&cached_index).unwrap_or_default();
    let placed = fa::exists(home.join(".loft").join("registry").join("demo-1.0.0"));
    let _ = fa::remove_dir_all(&tmp);

    let feed = loaded
        .expect("the offline load reads the cache")
        .expect("a feed");
    assert_eq!(
        feed.updated, "2026-11-16T00:00:00Z",
        "the newer feed is read"
    );
    assert_eq!(feed_kept, newer, "the seed did not replace it");
    assert!(
        !out.status.success(),
        "an older bundle is refused: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("older than the one already verified"),
        "for that reason: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(index_kept, newer_index, "the cached index is unchanged");
    assert!(!placed, "and no package was imported");
}

// ── `loft install` reaches packages only through the signed index ─────────────────────────
//
// A text list of a name, a version and a URL carries no hash and no signature, so a package
// fetched from it is whatever that URL serves.  No loft command reads one.

// Guards the finding written up in doc/security/2026-11-legacy-registry-env-removed.md.
/// A package that only a text list names is never fetched, wherever the list stands: beside a
/// signed registry that serves no index (`LOFT_REGISTRY` names the file, `LOFT_LEGACY_REGISTRY`
/// asks for it), as `LOFT_REGISTRY_URL` itself, and at the address of the index.  It names
/// `flat 1.0.0` at a zip the fixture serves — a complete package, so an install that trusted
/// the list would succeed.  With and without `--allow-unsigned` the install fails, the zip is
/// never asked for, and no `flat` reaches the library directory or the registry cache.
/// @falsified-at: f13fd9ac6 — by hand: the LOFT_LEGACY_REGISTRY route restored (download the
/// listed zip, install it) → the install succeeded.
#[test]
fn install_never_fetches_a_package_only_the_unsigned_list_names() {
    let tmp = tmpdir("install_unsigned_list");
    let home = tmp.join("home");
    let scratch = tmp.join("tmp");
    fa::create_dir_all(&scratch).unwrap();
    let zip = {
        use std::io::Write as _;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts: zip::write::FileOptions<()> = zip::write::FileOptions::default();
        w.start_file("flat-1.0.0/loft.toml", opts).unwrap();
        w.write_all(b"[package]\nname = \"flat\"\nversion = \"1.0.0\"\n\n[library]\nentry = \"src/flat.loft\"\n")
            .unwrap();
        w.start_file("flat-1.0.0/src/flat.loft", opts).unwrap();
        w.write_all(b"pub fn answer() -> integer { 42 }\n").unwrap();
        w.finish().unwrap().into_inner()
    };
    let mut files = HashMap::new();
    files.insert("/flat-1.0.0.zip".to_string(), zip);
    let server = FixtureServer::new(files);
    let list = format!("flat 1.0.0 {}\n", server.url_for("/flat-1.0.0.zip"));
    let list_file = tmp.join("registry.txt");
    write_file(&list_file, &list);
    {
        let mut served = server.files.lock().unwrap();
        served.insert("/registry.txt".to_string(), list.clone().into_bytes());
        served.insert("/list/index.json".to_string(), list.into_bytes());
    }
    for (address, says) in [
        ("/index.json", ""),
        ("/registry.txt", "names a text list"),
        ("/list/index.json", ""),
    ] {
        for flags in [&[][..], &["--allow-unsigned"][..]] {
            let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
                .arg("install")
                .arg("flat")
                .args(flags)
                .current_dir(&tmp)
                .env("HOME", &home)
                .env("LOFT_HOME", &home)
                .env("TMPDIR", &scratch)
                .env("XDG_CACHE_HOME", tmp.join("cache"))
                .env("LOFT_REGISTRY", &list_file)
                .env("LOFT_REGISTRY_URL", server.url_for(address))
                .env("LOFT_LEGACY_REGISTRY", "1")
                .env_remove("LOFT_OFFLINE")
                .output()
                .expect("run loft install");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success() && err.contains(says),
                "{address} {flags:?}: the install fails: {err}"
            );
            assert!(
                !fa::exists(home.join(".loft").join("lib").join("flat")),
                "{address} {flags:?}: nothing installed"
            );
            assert!(
                !fa::exists(home.join(".loft").join("registry").join("flat-1.0.0")),
                "{address} {flags:?}: nothing cached"
            );
        }
    }
    let asked = server.asked.lock().unwrap().clone();
    drop(server);
    assert!(
        !asked.iter().any(|p| p.ends_with(".zip")),
        "the package the text list names is never fetched: {asked:?}"
    );
    let _ = fa::remove_dir_all(&tmp);
}

// ── `loft registry sync`, `list` and `check` ──────────────────────────────────────────────

/// `loft registry <args>` with `home` as the home directory and `url` as the registry:
/// `(succeeded, stdout, stderr)`.
fn registry_command(home: &Path, url: &str, args: &[&str]) -> (bool, String, String) {
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("registry")
        .args(args)
        .env("HOME", home)
        .env("LOFT_HOME", home)
        .env("LOFT_REGISTRY_URL", url)
        .env_remove("LOFT_OFFLINE")
        .env_remove("LOFT_REGISTRY_SEED")
        .output()
        .expect("run loft registry");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// loft#3038: what `loft registry sync` fetched is what `list` and `check` read, also with
/// the registry gone, with each yanked and deprecated version shown as one; `check` fails for
/// an installed copy the registry yanked, and only for that; and an index without a signature
/// is refused by all three unless `--allow-unsigned` is given.
/// @falsified-at: 0801bff7fe — `sync` takes the unsigned index for a text list ("3 packages");
/// `list` and `check` after a sync with `--allow-unsigned` answer "no registry file found".
#[test]
fn list_and_check_read_the_index_that_sync_fetched() {
    let tmp = tmpdir("registry_list_check");
    let home = tmp.join("home");
    let row = |v: &str, more: &str| {
        format!(
            r#""{v}": {{"url": "u", "sha256": "0", "size": 1, "published": "", "loft": ""{more}}}"#
        )
    };
    let index = format!(
        r#"{{"schema_version": 1, "updated": "2026-01-01T00:00:00Z", "packages": {{
            "maths": {{"yanked": ["0.2.0"], "versions": {{{}, {}, {}}}}},
            "words": {{"yanked": [], "versions": {{{}}}}}}}}}"#,
        row("0.1.0", r#", "deprecated": "needs an old loft""#),
        row("0.2.0", ""),
        row("0.3.0", ""),
        row("1.0.0", ""),
    );
    let mut files = HashMap::new();
    files.insert("/index.json".to_string(), index.into_bytes());
    let server = FixtureServer::new(files);
    let url = server.url_for("/index.json");
    let install = |name: &str, version: &str| {
        write_file(
            &home.join(format!(".loft/registry/{name}-{version}/loft.toml")),
            &format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n"),
        );
    };

    for verb in ["sync", "list", "check"] {
        let (ok, out, err) = registry_command(&home, &url, &[verb]);
        assert!(
            !ok && out.is_empty(),
            "{verb} of an unsigned index: {out}{err}"
        );
    }
    let (ok, out, err) = registry_command(&home, &url, &["sync", "--allow-unsigned"]);
    assert!(ok && out.contains("2 packages, 4 versions"), "{out}{err}");
    // From here on the cached copy alone answers.
    drop(server);

    let offline = |verb: &[&str]| {
        let mut args = verb.to_vec();
        args.extend(["--offline", "--allow-unsigned"]);
        registry_command(&home, &url, &args)
    };
    let (ok, out, err) = registry_command(&home, &url, &["check", "--offline"]);
    assert!(
        !ok && out.is_empty(),
        "the cached copy is verified too: {out}{err}"
    );
    let (ok, out, err) = offline(&["list"]);
    assert!(ok, "{out}{err}");
    assert_eq!(
        out,
        "name                 newest       installed\n\
         maths                0.3.0\n  yanked: 0.2.0\n  deprecated: 0.1.0\n\
         words                1.0.0\n"
    );
    let (ok, out, err) = offline(&["check"]);
    assert!(ok && out == "no packages installed.\n", "{out}{err}");

    install("maths", "0.1.0");
    install("words", "1.0.0");
    let (ok, out, err) = offline(&["list", "--installed"]);
    assert!(
        ok && out.contains("0.3.0        0.1.0 (deprecated)")
            && out.contains("1.0.0        1.0.0\n"),
        "{out}{err}"
    );
    let (ok, out, err) = offline(&["check"]);
    assert!(
        ok && out.contains("deprecated  needs an old loft") && !out.contains("up to date"),
        "a deprecated copy is told and does not fail the check: {out}{err}"
    );
    install("maths", "0.2.0");
    let (ok, out, err) = offline(&["check"]);
    assert!(!ok && out.contains("0.2.0        YANKED"), "{out}{err}");
    let _ = fa::remove_dir_all(&tmp);
}

/// `LOFT_REGISTRY_URL` naming a text list is refused by each command that reads the registry,
/// with what it has to name.
#[test]
fn a_registry_url_that_names_a_text_list_is_refused() {
    let tmp = tmpdir("registry_text_list");
    for verb in ["sync", "list", "check"] {
        let (ok, _, err) = registry_command(
            &tmp.join("home"),
            "https://example.invalid/Registry.TXT?raw=1",
            &[verb, "--allow-unsigned"],
        );
        assert!(
            !ok && err.contains("names a text list") && err.contains("index.json"),
            "{verb}: {err}"
        );
    }
    let _ = fa::remove_dir_all(&tmp);
}

/// loft#3321: `loft --check` on a package with 12 unresolved `use` statements asks the
/// registry once across both passes and prints all 12 diagnostics unchanged.
#[test]
fn cli_check_with_unresolved_uses_asks_the_registry_once() {
    use std::fmt::Write as _;
    let tmp = tmpdir("index_once_cli_3321");
    let home = tmp.join("home");
    let entries = publish_versions(&tmp, "ax", &["0.1.0"], "");
    let served = format!(
        r#"{{"schema_version":1,"updated":"2026-06-01T00:00:00Z","packages":{{"ax":{{"categories":[],"yanked":[],"versions":{{{}}}}}}}}}"#,
        entries[0]
    );
    let mut files = HashMap::new();
    files.insert("/index.json".to_string(), served.into_bytes());
    let server = FixtureServer::new(files);
    let url = server.url_for("/index.json");

    let app = tmp.join("app");
    write_file(
        &app.join("loft.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    );
    let mut src = String::new();
    for i in 1..=12 {
        let _ = writeln!(src, "use zzmissing{i};");
    }
    src.push_str("fn main() { println(\"a\"); }\n");
    let x12 = app.join("x12.loft");
    write_file(&x12, &src);

    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(["--check", &x12.to_string_lossy()])
        .current_dir(&tmp)
        .env("HOME", &home)
        .env("LOFT_HOME", &home)
        .env("LOFT_REGISTRY_URL", &url)
        .env("LOFT_REGISTRY_SEED", tmp.join("no-seed"))
        .env_remove("LOFT_OFFLINE")
        .env_remove("LOFT_NO_AUTO_INSTALL")
        .output()
        .expect("run loft --check x12.loft");
    assert!(!out.status.success(), "unresolved uses must fail --check");
    let stderr = String::from_utf8_lossy(&out.stderr);
    for i in 1..=12 {
        assert!(
            stderr.contains(&format!("Library 'zzmissing{i}' not found")),
            "missing diagnostic for zzmissing{i}: {stderr}"
        );
    }
    let cli_gets = server
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.as_str() == "/index.json")
        .count();
    drop(server);
    let _ = fa::remove_dir_all(&tmp);
    assert_eq!(
        cli_gets, 1,
        "loft --check with 12 missing uses must ask /index.json once, got {cli_gets}"
    );
}

/// loft#3321: a run with many unresolved `use` statements reads the cached `index.json`
/// once and refreshes from the registry at most once, answering every remaining `use`,
/// manifest check, and unknown-name hint from the verified index already in memory.
#[test]
fn unresolved_uses_read_and_ask_the_registry_index_once_per_run() {
    let tmp = tmpdir("index_once_3321");
    let entries = publish_versions(&tmp, "ax", &["0.1.0"], "");
    let served = format!(
        r#"{{"schema_version":1,"updated":"2026-06-01T00:00:00Z","packages":{{"ax":{{"categories":[],"yanked":[],"versions":{{{}}}}}}}}}"#,
        entries[0]
    );
    let mut files = HashMap::new();
    files.insert("/index.json".to_string(), served.into_bytes());
    let server = FixtureServer::new(files);
    let url = server.url_for("/index.json");

    let home2 = tmp.join("home2");
    let reg_dir2 = home2.join(".loft/registry");
    write_file(
        &reg_dir2.join("index.json"),
        r#"{"schema_version":1,"updated":"2026-05-01T00:00:00Z","packages":{}}"#,
    );
    loft::registry_cache::stamp(
        &reg_dir2.join("index.json"),
        loft::registry_cache::now_secs(),
    );

    let _home = HomeGuard::set(&home2);
    let _reg = RegUrlGuard::set(&url);
    let _seed = SeedGuard::set(Some(&tmp.join("no-seed")));
    let opts = loft::install::InstallOptions {
        allow_unsigned: true,
        skip_lockfile: true,
        ..Default::default()
    };
    let reads_before = loft::registry_index::index_disk_reads();
    let mut run = loft::install::AutoInstallRun::default();
    for i in 1..=12 {
        let ans = loft::install::auto_install_for_run(
            &format!("zzmissing{i}"),
            None,
            &opts,
            None,
            &mut run,
        )
        .expect("unlisted package is Ok(None)");
        assert!(ans.is_none(), "zzmissing{i} is not in catalog");
    }
    let _ = loft::registry_index::packages_exporting_fn("no_such_fn");
    let _ = loft::registry_index::packages_exporting_type("NoSuchType");
    let _ = loft::registry_index::package_names();
    let _ = loft::install::newest_cached_releases();
    let disk_reads = loft::registry_index::index_disk_reads() - reads_before;
    let refresh_gets = server
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.as_str() == "/index.json")
        .count();

    drop(_seed);
    drop(_reg);
    drop(_home);
    drop(server);
    let _ = fa::remove_dir_all(&tmp);

    assert_eq!(
        disk_reads, 1,
        "12 missing uses + hint/release queries must read index.json from disk once, got {disk_reads}"
    );
    assert_eq!(
        refresh_gets, 1,
        "12 missing uses must refresh /index.json once, got {refresh_gets}"
    );
}
