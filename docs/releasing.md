# Releasing

A release is made by GitHub Actions from a tag. Nothing is built or signed on a developer's machine.

## What a release is

The release `v<version>` on GitHub holds:

| File | For |
| --- | --- |
| `ruthenium-windows-x86_64.exe` | Windows players to download; also what installed copies fetch |
| `ruthenium-linux-x86_64.tar.gz` | Linux players to download (a tarball keeps the right to run the file) |
| `ruthenium-linux-x86_64` | what installed copies on Linux fetch |
| `update-list.txt` | the signed list installed copies read (`crates/ruthenium-update`) |
| `SHA256SUMS.txt` | checksums |

Installed copies read `https://github.com/6a0/Ruthenium/releases/latest/download/update-list.txt`. GitHub's "latest" leaves out drafts and pre-releases, so a release must be a plain one, and the job publishes it only once every file is in it.

Both builds are the self-installing one (`ruthenium/self-install`), carry the exporter bundle, and are stripped of the release profile's line tables. Each is checked before it goes anywhere (`.github/check-release-build.sh`): no development-only offline login in it, the bundle in it, the right answer to `version`, and no more than 64 MiB. The Linux build is made in an Ubuntu 22.04 container and refused if it asks for a C library newer than glibc 2.35.

Not there yet: a signature on the Windows file, and any macOS build (it needs Developer ID signing and notarization).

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

To try a change on other machines before it is on `main`, push it to the `experimental` branch and start the workflow there (`gh workflow run release.yml --ref experimental`). That run only builds: the signing job is skipped, since the `release` environment admits `main` and `v*` tags alone. CI does not run for that branch, so run the tests before pushing. The branch may be rewritten at any time; what has proved itself goes to `main`.

## The signing key

Update lists are signed with an Ed25519 key. `KEYS` in `crates/ruthenium-update/src/lib.rs` holds the public halves installed copies accept: the releases' key and a spare.

- The releases' key is the secret `RUTHENIUM_UPDATE_KEY` of the repository's `release` environment. That environment must let `main` (for rehearsals and renewals) and `v*` tags use it.
- Only the workflows' signing jobs name that environment. They run GitHub's own actions and this repository's tools, and the key is in the environment of the one step that signs.
- `cargo xtask update-key <file>` makes a key and prints its public half. Keep the file somewhere that outlasts a restart, and a copy offline.
- To change keys: add the new public half to `KEYS`, release that (signed with the old key), wait until installed copies have it, then put the new key in the secret. A copy that never got that release can no longer update itself.

## Renewing the list

A list is believed for 90 days. The `Renew the update list` workflow signs the newest release's list again on the 1st and 15th of each month (`cargo xtask update-list --renew`): the same version and builds, a new serial and time. It reads no build, and refuses a list none of `KEYS` signed.

GitHub turns scheduled workflows off in a repository with no activity for 60 days. If that ever happens, turn it on again on the Actions page, or run it by hand.
