# A submitted library's tests ran on the machine that holds the registry signing key

## What was wrong

`scripts/vet-lib.sh` admits a library to the registry. It cloned the submitted repository and ran the library's tests (its loft code and any C part) as the maintainer, before a person had read its native code, on a development machine. The registry's signing keys are files on those machines, and a signature from one of them is what every `loft install` trusts.

Its risk check also classed a package by `#native` and `#rust` only, so a library whose native code was C (`#c` bindings, a `[c]` section) counted as pure loft, "auto-trustable".

## Who could reach it and how

A library submitter. A test, or a build step of the library's C part, runs with the maintainer's rights and can read the key file. With the key, an index or advisory feed can be signed that every client accepts, which undoes every other check the registry has. It needs a submission that a maintainer goes on to vet, so it is hard to pull off, but the reward is the whole registry.

## Cause in the code

Vetting was a local step of the maintainer's routine (`scripts/registry_maintain.sh` ran `vet-lib.sh` on each submission) with nothing separating the code it runs from the key beside it. The V6 risk tier in `vet-lib.sh` did not count `#c` or `[c]` as native code.

## Cure

- A submission is vetted in the registry's CI: `vet-submission.yml` in loft-lang/registry runs `vet-lib.sh --isolated` on the submission's pull request, on a fresh runner with read-only contents and no persisted credentials (loft-lang/registry#34). PASS is green; NEEDS REVIEW and FAIL are red, and the verdict is the PR's check.
- `vet-lib.sh` refuses a repository from outside the project on a machine that holds `~/.loft/trust-root/registry-signing-key.bin` (exit 4), before anything is fetched.
- A package with native code runs its tests only isolated, or with `--reviewed` after a person has read that code; V6 counts `#c` and `[c]` as native code.
- The maintainer's routine no longer runs submissions: it folds in what was merged after CI vetted it.

Accepted, by decision (2026-11-25): the signing keys stay software keys on the maintainers' machines, not hardware tokens. The protection is that untrusted code is kept off those machines, not how the key is stored.

Fixed on `main` in `7c6972f86` (PR #2640), first in daily build `fb49c3f12c` (2026-11-25), release v2026.12.0.

## Tests that guard it

- `tests/vet_lib_isolation.rs` — `an_outside_library_is_not_vetted_beside_a_signing_key` — with a signing key file present, an outside repository is refused with exit 4 and nothing is fetched; `--isolated`, the project's own repository and a machine without a key reach the clone.
- `vet-submission.yml` in loft-lang/registry self-tests when it changes: a pure-loft package answers PASS and a package with a C part answers NEEDS REVIEW.
