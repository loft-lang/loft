// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I77 — Registry / manifest / lockfile resolution

//! What is installed, held against the registry's signed index: `loft registry list` and
//! `loft registry check`.  The index comes from the loader every command shares
//! (`install::load_index`), so it is verified before it reaches this module.

use crate::registry_index::{self, Package, RegistryIndex, compare_semver};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// How an installed copy stands in the index.
#[derive(Debug, PartialEq, Eq)]
pub enum Standing<'a> {
    /// The registry withdrew this version.
    Yanked,
    /// Held for the projects that name it, taken by no range; why.
    Deprecated(&'a str),
    /// A newer version installs here.
    Outdated(&'a str),
    Current,
    /// The package is in the index, this version is not.
    NoSuchVersion,
    /// The index has no such package.
    Unknown,
}

/// The version `loft install <name>` takes on this loft: never a yanked, deprecated or
/// prerelease one.
fn newest(pkg: &Package) -> Option<&str> {
    let found = if pkg.name == "loft" {
        registry_index::find_newest_release(pkg, "*", false)
    } else {
        registry_index::find_best_version(pkg, "*", false)
    };
    found.map(|v| v.semver.as_str())
}

/// How `version` of the package `name` stands in `index`.
#[must_use]
pub fn standing<'a>(index: &'a RegistryIndex, name: &str, version: &str) -> Standing<'a> {
    let Some(pkg) = index.packages.get(name) else {
        return Standing::Unknown;
    };
    if pkg.yanked.iter().any(|y| y == version) {
        return Standing::Yanked;
    }
    let Some(row) = pkg.versions.get(version) else {
        return Standing::NoSuchVersion;
    };
    if let Some(why) = &row.deprecated {
        return Standing::Deprecated(why);
    }
    match newest(pkg) {
        Some(n) if compare_semver(n, version).is_gt() => Standing::Outdated(n),
        _ => Standing::Current,
    }
}

/// Every installed copy, `(name, version)` in order: the registry's (`~/.loft/registry`) and
/// those installed from a directory (`~/.loft/lib`).
#[must_use]
pub fn installed() -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = registry_index::installed_packages()
        .into_iter()
        .map(|(name, version, _)| (name, version))
        .chain(directory_installs(&lib_dir()))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| compare_semver(&a.1, &b.1)));
    all.dedup();
    all
}

/// Where `loft install <directory>` puts a package.
fn lib_dir() -> PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    Path::new(&home).join(".loft").join("lib")
}

/// `(name, version)` of each directory below `lib_dir` that holds a package.
fn directory_installs(lib_dir: &Path) -> Vec<(String, String)> {
    crate::file_access::read_dir(lib_dir)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            let manifest = entry.os_spelling().join("loft.toml");
            let about = crate::manifest::read_manifest(&manifest.to_string_lossy())?;
            Some((
                about
                    .name
                    .or_else(|| Some(entry.file_name()?.to_string()))?,
                about.version.unwrap_or_default(),
            ))
        })
        .collect()
}

/// `loft registry list [--installed]`: each package with the version that installs here, the
/// copies `installed`, and the versions the registry yanked or deprecated.
#[must_use]
pub fn list(index: &RegistryIndex, installed: &[(String, String)], only_installed: bool) -> String {
    let mut out = format!("{:<20} {:<12} installed\n", "name", "newest");
    for (name, pkg) in &index.packages {
        let copies: Vec<String> = installed
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| match standing(index, name, v) {
                Standing::Yanked => format!("{v} (YANKED)"),
                Standing::Deprecated(_) => format!("{v} (deprecated)"),
                Standing::Outdated(_) => format!("{v} (outdated)"),
                Standing::NoSuchVersion => format!("{v} (not in the registry)"),
                Standing::Current | Standing::Unknown => v.clone(),
            })
            .collect();
        if copies.is_empty() && only_installed {
            continue;
        }
        let row = format!(
            "{name:<20} {:<12} {}",
            newest(pkg).unwrap_or("\u{2014}"),
            copies.join(", ")
        );
        let _ = writeln!(out, "{}", row.trim_end());
        let mut withdrawn: Vec<&str> = pkg.yanked.iter().map(String::as_str).collect();
        let mut deprecated: Vec<&str> = pkg
            .versions
            .values()
            .filter(|v| v.deprecated.is_some() && !withdrawn.contains(&v.semver.as_str()))
            .map(|v| v.semver.as_str())
            .collect();
        for (what, versions) in [("yanked", &mut withdrawn), ("deprecated", &mut deprecated)] {
            if !versions.is_empty() {
                versions.sort_by(|a, b| compare_semver(a, b));
                let _ = writeln!(out, "  {what}: {}", versions.join(" "));
            }
        }
    }
    if only_installed {
        for (name, version) in installed {
            if !index.packages.contains_key(name) {
                let _ = writeln!(
                    out,
                    "{name:<20} {:<12} {version} (not in the registry)",
                    "\u{2014}"
                );
            }
        }
    }
    out
}

/// `loft registry check`: how each copy of `installed` stands, and whether one of them is
/// yanked, which fails the command.
#[must_use]
pub fn check(index: &RegistryIndex, installed: &[(String, String)]) -> (String, bool) {
    if installed.is_empty() {
        return ("no packages installed.\n".to_string(), false);
    }
    let have = |name: &str, version: &str| installed.iter().any(|(n, v)| n == name && v == version);
    let mut out = String::new();
    let (mut yanked, mut all_current) = (0, true);
    for (name, version) in installed {
        let said = match standing(index, name, version) {
            Standing::Yanked => {
                yanked += 1;
                format!("YANKED      withdrawn by the registry \u{2014} run: loft install {name}")
            }
            Standing::Deprecated(why) => format!("deprecated  {why}"),
            Standing::Outdated(n) if have(name, n) => {
                let _ = writeln!(
                    out,
                    "{name:<20} {version:<12} older copy  {n} is installed too"
                );
                continue;
            }
            Standing::Outdated(n) => {
                format!("outdated    {n} is out \u{2014} run: loft install {name}")
            }
            Standing::Current => {
                let _ = writeln!(out, "{name:<20} {version:<12} current");
                continue;
            }
            Standing::NoSuchVersion => "this version is not in the registry".to_string(),
            Standing::Unknown => "not in the registry".to_string(),
        };
        all_current = false;
        let _ = writeln!(out, "{name:<20} {version:<12} {said}");
    }
    if yanked > 0 {
        let _ = writeln!(
            out,
            "\n{yanked} yanked cop{} installed: replace {}.",
            if yanked == 1 { "y is" } else { "ies are" },
            if yanked == 1 { "it" } else { "them" }
        );
    } else if all_current {
        out.push_str("\nall installed packages are up to date.\n");
    }
    (out, yanked > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> RegistryIndex {
        let v = |semver: &str, more: &str| {
            format!(
                r#""{semver}": {{"url": "u", "sha256": "0", "size": 1, "published": "", "loft": "{more}}}"#
            )
        };
        let json = format!(
            r#"{{"schema_version": 1, "updated": "2026-01-01T00:00:00Z", "packages": {{
              "maths": {{"yanked": ["0.2.0"], "versions": {{{}, {}, {}, {}, {}, {}}}}},
              "gone": {{"yanked": ["1.0.0"], "versions": {{{}}}}}}}}}"#,
            v("0.1.0", r#"", "deprecated": "needs an old loft""#),
            v("0.2.0", "\""),
            v("0.9.0", ">=2026.9\""),
            v("0.10.0", "\""),
            v("0.11.0", ">=2999.1\""),
            v("0.12.0", r#"", "prerelease": true"#),
            v("1.0.0", "\""),
        );
        registry_index::parse_index(&json).expect("the index")
    }

    fn copies(all: &[(&str, &str)]) -> Vec<(String, String)> {
        all.iter()
            .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn each_standing() {
        let i = index();
        for (name, version, want) in [
            ("maths", "0.10.0", Standing::Current),
            ("maths", "0.9.0", Standing::Outdated("0.10.0")),
            ("maths", "0.2.0", Standing::Yanked),
            ("maths", "0.1.0", Standing::Deprecated("needs an old loft")),
            ("maths", "0.3.0", Standing::NoSuchVersion),
            ("gone", "1.0.0", Standing::Yanked),
            ("mine", "0.1.0", Standing::Unknown),
        ] {
            assert_eq!(standing(&i, name, version), want, "{name} {version}");
        }
    }

    #[test]
    fn a_yanked_copy_fails_the_check_and_an_older_one_beside_the_newest_does_not() {
        let i = index();
        let (said, fails) = check(&i, &copies(&[("maths", "0.9.0"), ("maths", "0.10.0")]));
        assert!(!fails && said.contains("0.10.0 is installed too"), "{said}");
        assert!(
            said.contains("all installed packages are up to date"),
            "{said}"
        );
        let (said, fails) = check(&i, &copies(&[("maths", "0.2.0"), ("maths", "0.10.0")]));
        assert!(
            fails && said.contains("YANKED") && !said.contains("up to date"),
            "{said}"
        );
        assert_eq!(
            check(&i, &[]),
            ("no packages installed.\n".to_string(), false)
        );
    }

    #[test]
    fn the_list_names_what_was_withdrawn() {
        let i = index();
        let mine = copies(&[("maths", "0.9.0"), ("mine", "0.1.0")]);
        let all = list(&i, &mine, false);
        assert!(
            all.contains("\ngone                 \u{2014}\n  yanked: 1.0.0\n"),
            "{all}"
        );
        assert!(
            all.contains("0.10.0       0.9.0 (outdated)\n  yanked: 0.2.0\n  deprecated: 0.1.0\n"),
            "{all}"
        );
        let own = list(&i, &mine, true);
        assert!(
            own.contains("0.1.0 (not in the registry)") && !own.contains("gone"),
            "{own}"
        );
    }
}
