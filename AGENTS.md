# Agent instructions

Quiver is a Rust workspace (`crates/*`). The desktop GUI in `crates/quiver-app` uses [Freya](https://freyaui.dev) 0.5.

## Skills

Skills live in `.agents/skills/<name>/SKILL.md` (open Agent Skills format). If your tool does not load skills on its own, read the matching file before you start the task.

| Skill | Use when |
| --- | --- |
| [`freya`](.agents/skills/freya/SKILL.md) | Writing or reviewing Freya GUI code: components, hooks, events, layout, themes, tests |

`.claude/skills/` symlinks to `.agents/skills/`. Edit the files under `.agents/`.
