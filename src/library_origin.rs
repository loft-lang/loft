// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

// @I82 — where a library's copy came from, for the admission of a sandboxed program.

//! Is the copy of a library that this program loaded the one our registry published, unchanged?
//!
//! The capability marks of such a library are believed (`@FR-Cap-Trusted`); those of any other copy
//! are judged by what the functions do.  A folder cannot say this of itself, as what it holds goes
//! along when it is copied.  The proof is the chain an install checks: the signed index names the
//! sha256 of a version's archive, and the archive, kept beside the folder since the install, holds
//! each file.  Only the admission of a sandboxed function that reaches a library asks.

use crate::file_access;
use crate::registry_index::{self, RegistryIndex};
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

/// What the registry says of the folder a library was loaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Published, signed, and every file as it was published.
    Registry,
    /// The folder is no installed release: a `--lib` directory, a `path` of a manifest, a folder
    /// beside the program.
    Elsewhere,
    /// An installed release that could not be held against the registry; the reason, for the reader.
    Unproven(String),
}

/// The answers of one admission: the index is read once, and each folder judged once.
#[derive(Default)]
pub struct Origins {
    index: Option<Result<RegistryIndex, String>>,
    folders: HashMap<PathBuf, Origin>,
}

impl Origins {
    /// The origin of the library whose source is `file`.
    pub fn of(&mut self, file: &str) -> Origin {
        let cache = registry_index::cache_dir();
        let Some((folder, name, version)) = release_of(&cache, Path::new(file)) else {
            return Origin::Elsewhere;
        };
        if let Some(known) = self.folders.get(&folder) {
            return known.clone();
        }
        let index = self.index.get_or_insert_with(crate::install::cached_index);
        let found = match index {
            Err(why) => Origin::Unproven(why.clone()),
            Ok(index) => judged(index, &folder, &name, &version, !offline()),
        };
        self.folders.insert(folder, found.clone());
        found
    }
}

fn offline() -> bool {
    std::env::var_os("LOFT_OFFLINE").is_some()
}

/// The installed release below `cache` that `file` is a source of: its folder, name and version.
fn release_of(cache: &Path, file: &Path) -> Option<(PathBuf, String, String)> {
    let plain = |p: &Path| file_access::plain_canonical(p);
    let (cache, file) = (plain(cache), plain(file));
    let folder = file.strip_prefix(&cache).ok()?.components().next()?;
    let called = folder.as_os_str().to_str()?;
    let bytes = called.as_bytes();
    let at = (1..bytes.len()).find(|&i| bytes[i - 1] == b'-' && bytes[i].is_ascii_digit())?;
    Some((
        cache.join(called),
        called[..at - 1].to_string(),
        called[at..].to_string(),
    ))
}

/// The archive an install keeps beside the folder of a release.
#[must_use]
pub fn archive_path(name: &str, version: &str) -> PathBuf {
    registry_index::cache_dir().join(format!("{name}-{version}.tar.gz"))
}

/// Keep `bytes`, the archive of a release that matched the signed index.
///
/// # Errors
/// The I/O error, as a sentence.
pub fn keep_archive(name: &str, version: &str, bytes: &[u8]) -> Result<(), String> {
    let path = archive_path(name, version);
    registry_index::replace_atomically(&path, bytes)
        .map_err(|e| format!("writing {}: {e}", path.display()))
}

/// Fetch the archive of an installed release that has none: a copy of an install that kept none.
///
/// # Errors
/// Returns a `String` error when the download fails or is not the one the index names.
pub fn fetch_missing_archive(
    index: &RegistryIndex,
    name: &str,
    version: &str,
) -> Result<(), String> {
    let path = archive_path(name, version);
    if file_access::exists(&path) {
        return Ok(());
    }
    let release = release_row(index, name, version)
        .ok_or_else(|| format!("the registry has no {name} {version}"))?;
    eprintln!("[registry] downloading {name} {version}");
    registry_index::download_verified(&release.url, &release.sha256, &path).map(|_| ())
}

fn release_row<'a>(
    index: &'a RegistryIndex,
    name: &str,
    version: &str,
) -> Option<&'a registry_index::Version> {
    index.packages.get(name)?.versions.get(version)
}

fn judged(
    index: &RegistryIndex,
    folder: &Path,
    name: &str,
    version: &str,
    may_fetch: bool,
) -> Origin {
    let Some(release) = release_row(index, name, version) else {
        return Origin::Unproven(format!("the registry has no {name} {version}"));
    };
    let path = folder
        .parent()
        .unwrap_or(folder)
        .join(format!("{name}-{version}.tar.gz"));
    if !file_access::exists(&path) && may_fetch {
        // What failed is said below: the archive is still not there.
        let _ = fetch_missing_archive(index, name, version);
    }
    let Ok(bytes) = file_access::read(&path) else {
        return Origin::Unproven(format!(
            "the download of {name} {version} is not on this machine, so its files cannot be held \
             against it; `loft install {name}@{version}` fetches it"
        ));
    };
    if crate::integrity::verify_sha256(&bytes, &release.sha256).is_err() {
        return Origin::Unproven(format!(
            "{} is not the archive the registry published",
            path.display()
        ));
    }
    match changed_file(&bytes, folder, &format!("{name}-{version}")) {
        Ok(None) => Origin::Registry,
        Ok(Some(file)) => Origin::Unproven(format!(
            "{} is not as it was published",
            folder.join(file).display()
        )),
        Err(why) => Origin::Unproven(why),
    }
}

/// The first file of `folder` that differs from the one `archive` holds below `top`: changed, gone,
/// or a loft source the archive does not have.
fn changed_file(archive: &[u8], folder: &Path, top: &str) -> Result<Option<String>, String> {
    let unreadable = |e: std::io::Error| format!("the archive of {top} does not read: {e}");
    let mut published: BTreeSet<String> = BTreeSet::new();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries().map_err(unreadable)? {
        let mut entry = entry.map_err(unreadable)?;
        if entry.header().entry_type() != tar::EntryType::Regular {
            continue;
        }
        let path = entry.path().map_err(unreadable)?.into_owned();
        let Some(inner) = path.strip_prefix(top).ok().and_then(Path::to_str) else {
            continue;
        };
        let inner = file_access::portable_str(inner);
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(unreadable)?;
        if file_access::read(folder.join(&inner)).ok().as_ref() != Some(&bytes) {
            return Ok(Some(inner));
        }
        published.insert(inner);
    }
    Ok(sources_below(folder, "")
        .into_iter()
        .find(|f| !published.contains(f)))
}

/// The loft sources below `folder`, by their path in it; not what a build left in a directory of
/// its own (`.loft`, `native-auto`).
fn sources_below(folder: &Path, at: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = file_access::read_dir(folder.join(at)) else {
        return out;
    };
    for e in entries {
        let Some(name) = file_access::file_name(&e) else {
            continue;
        };
        let inner = if at.is_empty() {
            name.clone()
        } else {
            format!("{at}/{name}")
        };
        if file_access::is_dir(folder.join(&inner)) {
            if !name.starts_with('.') && name != "native-auto" {
                out.extend(sources_below(folder, &inner));
            }
        } else if file_access::has_extension(&inner, "loft") {
            out.push(inner);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(top: &str, files: &[(&str, &str)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, body) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, format!("{top}/{name}"), body.as_bytes())
                .expect("append");
        }
        tar.into_inner().expect("tar").finish().expect("gzip")
    }

    fn index_with(sha256: &str) -> RegistryIndex {
        registry_index::parse_index(&format!(
            r#"{{"schema_version": 1, "updated": "x", "packages": {{"thing": {{"yanked": [],
               "versions": {{"1.0.0": {{"url": "u", "sha256": "{sha256}", "size": 1,
               "loft": ">=0.1", "published": "2026-07-31T00:00:00Z"}}}}}}}}}}"#
        ))
        .expect("an index")
    }

    /// The copy is the registry's as long as the index names the archive, the archive is there, and
    /// each file is the archive's; a build's own directory beside them changes nothing.
    /// @FR-Cap-Trusted
    #[test]
    fn a_copy_is_the_registrys_while_its_files_are_as_published() {
        let home =
            std::env::temp_dir().join(format!("loft-origin-{}", crate::file_access::scratch_tag()));
        let folder = home.join("thing-1.0.0");
        let files = [
            ("loft.toml", "[package]\n"),
            ("src/thing.loft", "fn a() {}\n"),
        ];
        let bytes = archive("thing-1.0.0", &files);
        let index = index_with(&crate::integrity::sha256_hex(&bytes));
        let of = |index: &RegistryIndex| judged(index, &folder, "thing", "1.0.0", false);
        let unproven = |o: Origin, why: &str| match o {
            Origin::Unproven(said) => assert!(said.contains(why), "{said}"),
            other => panic!("{other:?}, not {why}"),
        };
        for (name, body) in files {
            let at = folder.join(name);
            file_access::create_dir_all(at.parent().expect("a directory")).expect("mkdir");
            file_access::write(&at, body).expect("write");
        }
        unproven(of(&index), "`loft install thing@1.0.0` fetches it");
        let kept = home.join("thing-1.0.0.tar.gz");
        file_access::write(&kept, &bytes).expect("write");
        assert_eq!(of(&index), Origin::Registry);
        file_access::create_dir_all(folder.join("native-auto")).expect("mkdir");
        file_access::write(folder.join("native-auto/made.loft"), "").expect("write");
        assert_eq!(of(&index), Origin::Registry);

        unproven(
            of(&index_with("00")),
            "is not the archive the registry published",
        );
        let other = judged(&index, &folder, "thing", "2.0.0", false);
        unproven(other, "the registry has no thing 2.0.0");
        let extra = folder.join("src/other.loft");
        file_access::write(&extra, "").expect("write");
        unproven(of(&index), "other.loft is not as it was published");
        file_access::remove_file(&extra).expect("remove");
        file_access::write(folder.join("src/thing.loft"), "fn b() {}\n").expect("write");
        unproven(of(&index), "thing.loft is not as it was published");
        let _ = file_access::remove_dir_all(&home);
    }
}
