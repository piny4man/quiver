//! The user docs stay in step with the code: every command is in the README's
//! reference, the CHANGELOG has notes for this version, and links resolve.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    fs::read_to_string(repo().join(path)).unwrap_or_else(|e| panic!("reading {path}: {e}"))
}

/// The subcommands `quiver --help` lists, without `help` itself.
fn commands() -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_quiver"))
        .arg("--help")
        .output()
        .unwrap();
    let help = String::from_utf8(out.stdout).unwrap();
    help.lines()
        .skip_while(|line| *line != "Commands:")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_readme_documents_every_command() {
    let readme = read("README.md");
    let commands = commands();
    assert!(commands.len() >= 5, "parsed too few commands: {commands:?}");
    let missing: Vec<_> = commands
        .iter()
        .filter(|name| !readme.contains(&format!("### `quiver {name}")))
        .collect();
    assert!(missing.is_empty(), "README has no section for {missing:?}");
}

#[test]
fn the_changelog_has_notes_for_this_version() {
    let changelog = read("CHANGELOG.md");
    let heading = format!("## [{}] - ", env!("CARGO_PKG_VERSION"));
    assert!(
        changelog.lines().any(|line| line.starts_with(&heading)),
        "CHANGELOG.md has no `{heading}<date>` heading, which dist uses for release notes"
    );
}

/// The release installer only copies the binaries; `install.sh` also adds
/// the launcher entry, so it is the command the README gives.
#[test]
fn the_readme_installs_with_the_script_that_adds_the_launcher_entry() {
    let readme = read("README.md");
    assert!(
        readme.contains("/main/install.sh | sh"),
        "README does not install with install.sh"
    );
    assert!(
        !readme.contains("quiver-installer.sh | sh"),
        "README still runs the release installer directly"
    );
}

#[test]
fn maintainer_steps_live_in_contributing_not_the_readme() {
    let readme = read("README.md");
    let contributing = read("CONTRIBUTING.md");
    assert!(
        readme.contains("](CONTRIBUTING.md)"),
        "README does not link CONTRIBUTING.md"
    );
    assert!(
        !readme.contains("Releasing"),
        "README still holds the release steps"
    );
    assert!(
        contributing.contains("## Releasing"),
        "CONTRIBUTING.md has no release steps"
    );
}

#[test]
fn relative_links_in_the_user_docs_point_at_files() {
    let mut pages = vec![
        "README.md".to_owned(),
        "CHANGELOG.md".to_owned(),
        "CONTRIBUTING.md".to_owned(),
    ];
    for entry in fs::read_dir(repo().join("docs")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "md") {
            pages.push(format!(
                "docs/{}",
                path.file_name().unwrap().to_str().unwrap()
            ));
        }
    }
    let mut broken = Vec::new();
    for page in &pages {
        let dir = repo().join(page).parent().unwrap().to_path_buf();
        for target in link_targets(&read(page)) {
            let file = target.split('#').next().unwrap();
            if file.is_empty() || target.contains("://") || target.starts_with("mailto:") {
                continue;
            }
            if !dir.join(file).exists() {
                broken.push(format!("{page} -> {target}"));
            }
        }
    }
    assert!(broken.is_empty(), "broken links: {broken:?}");
}

/// The targets of `[text](target)` and `src="target"` in a Markdown page.
fn link_targets(page: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    for (open, close) in [("](", ')'), ("src=\"", '"')] {
        let mut rest = page;
        while let Some(at) = rest.find(open) {
            rest = &rest[at + open.len()..];
            if let Some(end) = rest.find(close) {
                targets.push(&rest[..end]);
            }
        }
    }
    targets
}

#[test]
fn link_targets_finds_markdown_links_and_image_sources() {
    let page = "See [a](docs/a.md#x) and <img src=\"b.png\"> and [c](https://c.example).";
    assert_eq!(
        link_targets(page),
        ["docs/a.md#x", "https://c.example", "b.png"]
    );
}
