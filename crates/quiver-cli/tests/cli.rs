//! The `quiver` binary against a temporary store and fake browsers.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use quiver_core::{NewTabSet, Store, TabEntry, TabSet};
use tempfile::TempDir;
use url::Url;

const URLS: [&str; 2] = ["https://one.example/", "https://two.example/"];

struct Home {
    dir: TempDir,
}

impl Home {
    /// A home whose default browser is a fake Brave, with a fake Zen also
    /// installed, and an `Operations` set in the database. Each fake appends
    /// one line per call, with its arguments, to `<name>.log`.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = Self { dir };
        for sub in ["bin", "config", "data/applications", "data/quiver", "none"] {
            fs::create_dir_all(home.path(sub)).unwrap();
        }
        home.fake_browser("brave", "brave-browser.desktop");
        home.fake_browser("zen", "zen.desktop");
        fs::write(
            home.path("config/mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/https=brave-browser.desktop\n",
        )
        .unwrap();

        home.store()
            .await
            .create(NewTabSet {
                name: "Operations".into(),
                tabs: URLS
                    .iter()
                    .map(|u| TabEntry::new(Url::parse(u).unwrap()))
                    .collect(),
                ..Default::default()
            })
            .await
            .unwrap();
        home
    }

    fn fake_browser(&self, name: &str, desktop_id: &str) {
        let bin = self.path(&format!("bin/{name}"));
        fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho \"$*\" >> \"{}\"\n",
                self.log(name).display()
            ),
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            self.path(&format!("data/applications/{desktop_id}")),
            format!(
                "[Desktop Entry]\nType=Application\nExec={} %U\n",
                bin.display()
            ),
        )
        .unwrap();
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn log(&self, browser: &str) -> PathBuf {
        self.path(&format!("{browser}.log"))
    }

    async fn store(&self) -> Store {
        Store::open(&self.path("data/quiver/quiver.db"))
            .await
            .unwrap()
    }

    async fn sets(&self) -> Vec<TabSet> {
        self.store().await.list().await.unwrap()
    }

    fn quiver(&self, args: &[&str]) -> Output {
        self.quiver_with_stdin(args, "")
    }

    fn quiver_with_stdin(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_quiver"))
            .args(args)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_CONFIG_DIRS", self.path("none"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_DATA_DIRS", self.path("none"))
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

/// Waits until `path` has `lines` lines and returns them.
fn wait_for_lines(path: &Path, lines: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let text = fs::read_to_string(path).unwrap_or_default();
        if text.lines().count() >= lines || Instant::now() > deadline {
            return text.lines().map(String::from).collect();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn urls(set: &TabSet) -> Vec<&str> {
    set.tabs.iter().map(|t| t.url.as_str()).collect()
}

// --- open ---

#[tokio::test]
async fn open_launches_the_named_set_case_insensitively() {
    let home = Home::new().await;

    let out = home.quiver(&["open", "operations"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        wait_for_lines(&home.log("brave"), 1),
        [format!("--new-window {} {}", URLS[0], URLS[1])]
    );
}

#[tokio::test]
async fn open_browser_flag_overrides_the_default() {
    let home = Home::new().await;

    let out = home.quiver(&["open", "Operations", "--browser", "zen"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        wait_for_lines(&home.log("zen"), 2),
        [
            format!("--new-window {}", URLS[1]),
            format!("--new-tab {}", URLS[0])
        ]
    );
    assert!(!home.log("brave").exists());
}

#[tokio::test]
async fn open_rejects_an_unsupported_browser() {
    let home = Home::new().await;

    let out = home.quiver(&["open", "Operations", "--browser", "chrome"]);

    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("chrome"), "{}", stderr(&out));
}

#[tokio::test]
async fn open_unknown_set_fails_with_a_message() {
    let home = Home::new().await;

    let out = home.quiver(&["open", "Missing"]);

    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("no tab set named \"Missing\""),
        "{}",
        stderr(&out)
    );
    assert!(!home.log("brave").exists());
}

#[tokio::test]
async fn open_without_a_name_prints_usage() {
    let home = Home::new().await;

    let out = home.quiver(&["open"]);

    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("<NAME>"), "{}", stderr(&out));
}

// --- list ---

#[tokio::test]
async fn list_shows_each_set_with_its_tab_count() {
    let home = Home::new().await;

    let out = home.quiver(&["list"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    let line = text.lines().find(|l| l.starts_with("Operations")).unwrap();
    assert!(line.contains("2 tabs"), "{line}");
}

#[tokio::test]
async fn list_names_prints_only_names_sorted() {
    let home = Home::new().await;
    assert!(
        home.quiver(&["add", "alpha", "https://a.example/"])
            .status
            .success()
    );

    let out = home.quiver(&["list", "--names"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "alpha\nOperations\n");
}

// --- add ---

#[tokio::test]
async fn add_creates_a_set_and_defaults_the_scheme_to_https() {
    let home = Home::new().await;

    let out = home.quiver(&["add", "Docs", "https://a.example/x", "b.example"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let sets = home.sets().await;
    let docs = sets.iter().find(|s| s.name == "Docs").unwrap();
    assert_eq!(urls(docs), ["https://a.example/x", "https://b.example/"]);
}

#[tokio::test]
async fn add_to_an_existing_set_appends_and_keeps_its_name() {
    let home = Home::new().await;

    let out = home.quiver(&["add", "operations", "https://three.example/"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let sets = home.sets().await;
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].name, "Operations");
    assert_eq!(urls(&sets[0]), [URLS[0], URLS[1], "https://three.example/"]);
}

#[tokio::test]
async fn add_reads_a_pasted_url_list_from_stdin() {
    let home = Home::new().await;

    let out = home.quiver_with_stdin(
        &["add", "Pasted"],
        "https://x.example/\n\n# a comment\ny.example  https://z.example/\n",
    );

    assert!(out.status.success(), "{}", stderr(&out));
    let sets = home.sets().await;
    let pasted = sets.iter().find(|s| s.name == "Pasted").unwrap();
    assert_eq!(
        urls(pasted),
        [
            "https://x.example/",
            "https://y.example/",
            "https://z.example/"
        ]
    );
}

#[tokio::test]
async fn add_with_an_invalid_url_saves_nothing() {
    let home = Home::new().await;

    let out = home.quiver(&["add", "Bad", "https://ok.example/", "https://[broken"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("https://[broken"), "{}", stderr(&out));
    assert_eq!(home.sets().await.len(), 1);
}

#[tokio::test]
async fn add_without_urls_is_an_error() {
    let home = Home::new().await;

    let out = home.quiver(&["add", "Empty"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("no URLs"), "{}", stderr(&out));
    assert_eq!(home.sets().await.len(), 1);
}
