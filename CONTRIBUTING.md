# Contributing to Quiver

Quiver is a Rust workspace under `crates/`:

| Crate | What it holds |
| --- | --- |
| `quiver-core` | The tab set model and the SQLite store |
| `quiver-launch` | Finding browsers, opening sets and capturing windows |
| `quiver-sync` | Sync between paired devices over iroh |
| `quiver-app` | The desktop app, built with [Freya](https://freyaui.dev) |
| `quiver` | The `quiver` and `quiver-app` binaries |

[AGENTS.md](AGENTS.md) has notes for coding agents, including the Freya skill.

## Build and run

On Debian or Ubuntu, Freya needs these system libraries:

```sh
sudo apt install pkg-config libfontconfig1-dev libfreetype-dev libgl-dev libegl-dev libgles-dev libwayland-dev
```

Then:

```sh
cargo run -p quiver --bin quiver -- list         # the command line
cargo run --release -p quiver --bin quiver-app   # the app, built for speed
```

## Checks

CI runs these on every pull request. Run them before you push:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo build --workspace --all-targets
cargo test --workspace
```

Add a test that fails without your change. `crates/quiver/tests/docs.rs` also checks the docs: every command needs a section in the README, and relative links must point at files.

## Performance

People keep sets with hundreds of tabs, so the app must stay fast with long lists.

- `cargo bench-gui` times the app with a 500-tab set: open, type, scroll, remove a tab and switch sets.
- `cargo profile-gui` runs the same bench with the [hotpath](https://github.com/pawurb/hotpath) report of which renders take the time.
- For a change under `crates/quiver-app`, run `cargo profile-gui` before and after, and put both sets of numbers in the pull request.
- To profile the real app, run `cargo run --release -p quiver --bin quiver-app --features hotpath`. The report prints when the window closes.

## Pull requests

- Branch names look like `feat/set-search` or `fix/zen-window`.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/): `feat(quiver-app): add set search`.
- Add user-visible changes to the **Unreleased** section of [CHANGELOG.md](CHANGELOG.md).

## Releasing

1. In [CHANGELOG.md](CHANGELOG.md), rename **Unreleased** to the new version and today's date, for example `## [1.1.0] - 2027-01-15`. Add a new, empty **Unreleased** section above it, and update the compare links at the bottom.
2. Set the same version in the root `Cargo.toml`, and run `cargo build` to update `Cargo.lock`.
3. Merge, then push a version tag from `main`: `git tag -a v1.1.0 -m "Quiver 1.1.0" && git push origin v1.1.0`.

The `Release` workflow builds x86_64 and aarch64 with [dist](https://opensource.axo.dev/cargo-dist/). It publishes a GitHub Release with the tarballs, checksums and the installer, and uses the version's changelog section as the release notes. The tag must match the version in `Cargo.toml`.

The same tag runs the `Queue image` workflow, which builds `deploy/queue/Dockerfile` on amd64 and arm64 runners and pushes `ghcr.io/piny4man/quiver-queue` with the version, minor, major and `latest` tags. The first push creates a private package: make it public once under the package's settings on GitHub. Pull requests that touch the queue build the image without pushing it.

To preview the release notes before you tag, run `dist manifest --tag v1.1.0`.

After changing `dist-workspace.toml`, run `dist generate` to refresh `.github/workflows/release.yml`.

The install command in the README runs `install.sh` from `main`. It downloads the latest release's `quiver-installer.sh`, which only copies the binaries, and then runs `quiver desktop install` to add the launcher entry. A change to `install.sh` reaches users when it merges, not when you tag. `crates/quiver/tests/install.rs` runs it against a fake release.
