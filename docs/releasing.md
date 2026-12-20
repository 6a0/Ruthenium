# Releasing

A release is made by GitHub Actions from a tag. Nothing is built or signed on a developer's machine.

## What a release is

The release `v<version>` on GitHub holds:

| File | For |
| --- | --- |
| `ruthenium-windows-x86_64.exe` | Windows players to download; also what installed copies fetch |
| `ruthenium-linux-x86_64.tar.gz` | Linux players to download (a tarball keeps the right to run the file) |
| `ruthenium-linux-x86_64` | what installed copies on Linux fetch |
| `ruthenium-macos-universal.zip` | Mac players to download (Apple silicon and Intel); also what installed copies fetch |
| `update-list.txt` | the signed list installed copies read (`crates/ruthenium-update`) |
| `SHA256SUMS.txt` | checksums |

Installed copies read `https://github.com/6a0/Ruthenium/releases/latest/download/update-list.txt`. GitHub's "latest" leaves out drafts and pre-releases, so a release must be a plain one, and the job publishes it only once every file is in it.

Every build is the self-installing one (`ruthenium/self-install`), carries the exporter bundle, and is stripped of the release profile's line tables. Each is checked before it goes anywhere (`.github/check-release-build.sh`): no development-only offline login in it, the bundle in it, the right answer to `version`, and no more than 64 MiB. The Linux build is made in an Ubuntu 22.04 container and refused if it asks for a C library newer than glibc 2.35.

The macOS build is one universal program (`aarch64-apple-darwin` and `x86_64-apple-darwin`, joined with `lipo`; each half is checked on its own) in `Ruthenium.app` with the pinned MoltenVK (`cargo xtask bundle`), zipped with `ditto`. The update list names that zip for both `macos-aarch64` and `macos-x86_64`. An installed copy accepts an update only if it is signed like itself: by the same Developer ID, or for an ad hoc copy, by any valid signature (the list's own signature and SHA-256 are what vouch for it then).

Not there yet: a signature on the Windows file.

## Signing and notarising the macOS build

Without these repository secrets the macOS build is signed ad hoc and not notarised: it runs, and updates itself, but Gatekeeper asks each player to allow it once (the release notes say how). With them it is signed with the Developer ID and the hardened runtime, notarised and stapled:

| Secret | What |
| --- | --- |
| `MACOS_CERTIFICATE` | the "Developer ID Application" certificate and its private key, exported as `.p12`, in base64 |
| `MACOS_CERTIFICATE_PASSWORD` | that `.p12`'s password |
| `MACOS_SIGNING_IDENTITY` | the certificate's name, `Developer ID Application: <name> (<team id>)` |
| `MACOS_NOTARY_APPLE_ID` | the Apple ID that submits for notarisation |
| `MACOS_NOTARY_TEAM_ID` | the team id |
| `MACOS_NOTARY_PASSWORD` | an app-specific password of that Apple ID |

Copies installed from an ad hoc release accept a Developer ID one as an update, but not the other way round: once releases are signed with a Developer ID, keep signing them with it.

## Making one

1. Set `version` under `[workspace.package]` in `Cargo.toml` (and let `Cargo.lock` follow: `cargo check`). Three numbers, nothing else: the updater orders versions as numbers and dots, so there is no `-beta`. It must be higher than every release before it.
2. Commit, push to `main`, and wait for CI to pass on that commit.
3. Tag that commit and push the tag:

   ```sh
   git tag v0.1.0
   git push origin v0.1.0
   ```

The `Release` workflow then checks the tag against the version, that the commit is on `main` and that CI passed for it, builds, signs and publishes.

**A tag is for good.** The repository's `versions` ruleset lets no `v*` tag be moved or deleted. If the workflow fails after the tag is pushed, run it again from the Actions page when the cause was outside the repository; when it needs a change to the repository, that change is a new commit and so a new version.

## Rehearsing

Start the `Release` workflow by hand on `main` (Actions, "Run workflow", or `gh workflow run release.yml`). It builds the same files and keeps them with the run for 14 days, signs a list to show that signing works and throws it away, and releases nothing. Do this before the first release and after any change to the workflow. It is also how to get a build to hand to a tester.

## The signing key

Update lists are signed with an Ed25519 key. `KEYS` in `crates/ruthenium-update/src/lib.rs` holds the public halves installed copies accept: the releases' key and a spare.

- The releases' key is the secret `RUTHENIUM_UPDATE_KEY` of the repository's `release` environment. That environment must let `main` (for rehearsals and renewals) and `v*` tags use it.
- Only the workflows' signing jobs name that environment. They run GitHub's own actions and this repository's tools, and the key is in the environment of the one step that signs.
- `cargo xtask update-key <file>` makes a key and prints its public half. Keep the file somewhere that outlasts a restart, and a copy offline.
- To change keys: add the new public half to `KEYS`, release that (signed with the old key), wait until installed copies have it, then put the new key in the secret. A copy that never got that release can no longer update itself.

## Renewing the list

A list is believed for 90 days. The `Renew the update list` workflow signs the newest release's list again on the 1st and 15th of each month (`cargo xtask update-list --renew`): the same version and builds, a new serial and time. It reads no build, and refuses a list none of `KEYS` signed.

GitHub turns scheduled workflows off in a repository with no activity for 60 days. If that ever happens, turn it on again on the Actions page, or run it by hand.
