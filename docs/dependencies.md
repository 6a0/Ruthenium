# Dependencies

What Ruthenium is made from, how it is held in place, and who notices when something is wrong with it.

| | Held in place by | Checked by |
|---|---|---|
| Crates | `Cargo.lock`; release builds are made with `--locked` | `cargo audit`, daily |
| Actions in the workflows | `.github/workflows/actions.lock` | `gh actions-lock --verify`, daily |
| Downloaded tools (glslc, MoltenVK, cargo-audit and others) | a SHA-256 where they are fetched | that hash |

The daily checks are the `Dependencies` workflow, which also runs on every push to `main` and every pull request. It is not part of CI, and a release doesn't wait for it: look at it before making one. GitHub turns scheduled workflows off after 60 days without activity.

## Actions

A tag like `@v4` can be moved to other code by whoever holds the action's repository, and the actions in the release's build jobs could change what is then signed. `actions.lock` names the commit each one runs, and GitHub refuses to run a workflow that uses an action the file doesn't have.

After adding or changing a `uses:` line, bring the file up to date and commit it with the change:

```sh
gh extension install github/gh-actions-lock   # once
gh actions-lock
```

If that is forgotten, the workflow doesn't start at all: `gh run list` says `startup_failure`, and no job shows.

`dtolnay/rust-toolchain@stable` is a branch, which Dependabot doesn't follow. `gh actions-lock --relock` moves it on. It is the action that is locked, not the compiler: that is the newest stable Rust.

## Crates

```sh
cargo audit --deny unsound   # what the workflow runs
```

It fails for a known vulnerability and for unsound code. Crates nobody maintains any more are only listed. If a finding can't be mended and doesn't concern Ruthenium, ignore it by its ID in `.cargo/audit.toml`, with the reason.

### Held back

`.github/dependabot.yml` leaves these versions out. Take the line there away with the reason.

| Crate | Stays at | Until |
|---|---|---|
| `ureq` | 3.5 | we choose the TLS provider ourselves: 3.6's `rustls` feature takes `aws-lc-rs` in `ring`'s place, a second C library to build on every system |
| `nalgebra` | 0.34 | `fdsm` uses 0.35: its types are what we hand over |
| `tracy-client` | 0.18 | `profiling` uses 0.19: both must be one client, and the Tracy that reads it has to match |

## Dependabot

`.github/dependabot.yml` asks for one pull request a month for the actions, which brings `actions.lock` along, and one for the crates' minor and patch versions; a crate's major version comes on its own. Versions younger than a week wait. `ash` is left out: it is pinned to a commit in `Cargo.toml`.

CI runs on these pull requests, but nothing in it runs `release.yml`. After merging one that changes an action used there, rehearse a release ([releasing.md](releasing.md)).
