//! `quiver open <name>` against a temporary store and a fake browser.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use quiver_core::{NewTabSet, Store, TabEntry};
use tempfile::TempDir;
use url::Url;

const URLS: [&str; 2] = ["https://one.example/", "https://two.example/"];

struct Home {
    dir: TempDir,
}

impl Home {
    /// A home whose default browser is a fake Brave that logs its arguments,
    /// with an `Operations` set stored in the database.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = Self { dir };
        for sub in ["bin", "config", "data/applications", "data/quiver", "none"] {
            fs::create_dir_all(home.path(sub)).unwrap();
        }
        let brave = home.path("bin/brave");
        fs::write(
            &brave,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}.tmp\"\nmv \"{0}.tmp\" \"{0}\"\n",
                home.log().display()
            ),
        )
        .unwrap();
        fs::set_permissions(&brave, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            home.path("data/applications/brave-browser.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nExec={} %U\n",
                brave.display()
            ),
        )
        .unwrap();
        fs::write(
            home.path("config/mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/https=brave-browser.desktop\n",
        )
        .unwrap();

        let store = Store::open(&home.path("data/quiver/quiver.db"))
            .await
            .unwrap();
        store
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

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn log(&self) -> PathBuf {
        self.path("brave.log")
    }

    fn quiver(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_quiver"))
            .args(args)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_CONFIG_DIRS", self.path("none"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_DATA_DIRS", self.path("none"))
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
    }
}

fn wait_for(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::read_to_string(path).unwrap_or_default()
}

#[tokio::test]
async fn open_launches_the_named_set_case_insensitively() {
    let home = Home::new().await;

    let out = home.quiver(&["open", "operations"]);

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        wait_for(&home.log()).lines().collect::<Vec<_>>(),
        ["--new-window", URLS[0], URLS[1]]
    );
}

#[tokio::test]
async fn open_unknown_set_fails_with_a_message() {
    let home = Home::new().await;

    let out = home.quiver(&["open", "Missing"]);

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no tab set named \"Missing\""), "{stderr}");
    assert!(!home.log().exists());
}

#[tokio::test]
async fn open_without_a_name_prints_usage() {
    let home = Home::new().await;

    let out = home.quiver(&["open"]);

    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("usage: quiver open <name>"));
}
