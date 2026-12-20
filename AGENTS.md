# Agent instructions

Quiver is a Rust workspace (`crates/*`). The `quiver` package (`crates/quiver`) ships both binaries: the `quiver` CLI and the `quiver-app` desktop app. The desktop app's code is the `crates/quiver-app` library, which uses [Freya](https://freyaui.dev) 0.5.

## Skills

Skills live in `.agents/skills/<name>/SKILL.md` (open Agent Skills format). If your tool does not load skills on its own, read the matching file before you start the task.

| Skill | Use when |
| --- | --- |
| [`freya`](.agents/skills/freya/SKILL.md) | Writing or reviewing Freya GUI code: components, hooks, events, layout, themes, tests |

`.claude/skills/` symlinks to `.agents/skills/`. Edit the files under `.agents/`.

## Performance

Users keep sets with hundreds of tabs, so the GUI must stay fast with long lists.

- `cargo bench-gui` times the GUI with a 500-tab set: open, type, scroll, remove a tab, switch sets.
- `cargo profile-gui` runs the same bench with the [hotpath](https://github.com/pawurb/hotpath) report, showing which renders take the time.
- For any change under `crates/quiver-app`, run `cargo profile-gui` before and after the change. Put both sets of numbers in the PR.
- Timings are not checked in CI, because they vary too much. The guard is the test that checks only visible tab rows are built (`a_long_set_mounts_only_the_visible_tab_rows`). Keep long lists virtualized.
- To profile the real app, run `cargo run --release -p quiver --bin quiver-app --features hotpath`. The report prints when the window closes.
