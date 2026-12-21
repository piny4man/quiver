//! The `quiver` binary against a temporary store and fake browsers.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use quiver_core::{BrowserKind, NewTabSet, Store, TabEntry, TabSet};
use tempfile::TempDir;
use url::Url;
use uuid::Uuid;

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
        self.run(Path::new(env!("CARGO_BIN_EXE_quiver")), args, stdin)
    }

    /// Copies `quiver` into `<home>/install`, next to a fake `quiver-app`,
    /// as the installer lays them out. Returns the copied `quiver`.
    fn install_binaries(&self) -> PathBuf {
        let dir = self.path("install");
        fs::create_dir_all(&dir).unwrap();
        let quiver = dir.join("quiver");
        fs::copy(env!("CARGO_BIN_EXE_quiver"), &quiver).unwrap();
        fs::write(dir.join("quiver-app"), "fake").unwrap();
        quiver
    }

    fn run(&self, program: &Path, args: &[&str], stdin: &str) -> Output {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_CONFIG_DIRS", self.path("none"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_DATA_DIRS", self.path("none"))
            // Only the fakes: a browser installed on this machine must not
            // count, or be started.
            .env("PATH", self.path("bin"))
            // No session bus, so no test can reach the real keyring.
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", self.path("none/bus").display()),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // An executable a test has just written can still be open for
        // writing in a child another test thread forked meanwhile; Linux
        // then refuses to run it ("Text file busy") until that child execs.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut child = loop {
            match command.spawn() {
                Err(e)
                    if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                spawned => break spawned.unwrap(),
            }
        };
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

/// Writes a Zen profile `main` whose running session has these windows of
/// `(url, title)` tabs; the last window had focus.
fn zen_session(home: &Home, windows: &[&[(&str, &str)]]) {
    let root = home.path(".zen");
    fs::create_dir_all(root.join("main/sessionstore-backups")).unwrap();
    fs::write(
        root.join("profiles.ini"),
        "[Profile0]\nName=main\nIsRelative=1\nPath=main\n",
    )
    .unwrap();
    let windows: Vec<serde_json::Value> = windows
        .iter()
        .map(|tabs| {
            let tabs: Vec<serde_json::Value> = tabs
                .iter()
                .map(|(url, title)| {
                    serde_json::json!({ "entries": [{ "url": url, "title": title }], "index": 1 })
                })
                .collect();
            serde_json::json!({ "tabs": tabs, "selected": 1 })
        })
        .collect();
    let raw = serde_json::to_vec(&serde_json::json!({
        "windows": windows,
        "selectedWindow": windows.len(),
    }))
    .unwrap();
    let mut bytes = b"mozLz40\0".to_vec();
    bytes.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&lz4_flex::block::compress(&raw));
    fs::write(
        root.join("main/sessionstore-backups/recovery.jsonlz4"),
        bytes,
    )
    .unwrap();
}

/// Writes a Brave `Default` profile whose session (Chromium's SNSS format)
/// has one window with these tabs.
fn brave_session(home: &Home, tabs: &[(&str, &str)]) {
    let root = home.path("config/BraveSoftware/Brave-Browser");
    fs::create_dir_all(root.join("Default/Sessions")).unwrap();
    fs::write(
        root.join("Local State"),
        r#"{"profile":{"info_cache":{"Default":{"name":"Person 1"}}}}"#,
    )
    .unwrap();
    fn command(out: &mut Vec<u8>, id: u8, ints: &[i32], tail: &[u8]) {
        let mut contents: Vec<u8> = ints.iter().flat_map(|v| v.to_le_bytes()).collect();
        contents.extend_from_slice(tail);
        out.extend_from_slice(&(contents.len() as u16 + 1).to_le_bytes());
        out.push(id);
        out.extend(contents);
    }
    fn string(out: &mut Vec<u8>, len: usize, data: &[u8]) {
        out.extend_from_slice(&(len as i32).to_le_bytes());
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    let mut bytes = b"SNSS\x03\0\0\0".to_vec();
    command(&mut bytes, 9, &[1, 0], &[]);
    for (tab, (url, title)) in (10..).zip(tabs) {
        command(&mut bytes, 0, &[1, tab], &[]);
        command(&mut bytes, 2, &[tab, tab - 10], &[]);
        let mut pickle = Vec::new();
        pickle.extend_from_slice(&tab.to_le_bytes());
        pickle.extend_from_slice(&0i32.to_le_bytes());
        string(&mut pickle, url.len(), url.as_bytes());
        let title: Vec<u16> = title.encode_utf16().collect();
        let title_bytes: Vec<u8> = title.iter().flat_map(|u| u.to_le_bytes()).collect();
        string(&mut pickle, title.len(), &title_bytes);
        string(&mut pickle, 0, &[]);
        pickle.extend_from_slice(&0i32.to_le_bytes());
        let mut payload = (pickle.len() as u32).to_le_bytes().to_vec();
        payload.extend(pickle);
        command(&mut bytes, 6, &[], &payload);
    }
    fs::write(
        root.join("Default/Sessions/Session_13441636758672565"),
        bytes,
    )
    .unwrap();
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
    let lines = wait_for_lines(&home.log("zen"), 2);
    assert_eq!(lines[0], format!("--new-window {}", URLS[1]));
    assert!(lines[1].starts_with("--data data:text/html"), "{lines:?}");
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
async fn open_browser_flag_for_a_browser_that_is_not_installed_fails() {
    let home = Home::new().await;

    let out = home.quiver(&["open", "Operations", "--browser", "firefox"]);

    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("firefox is not installed"),
        "{}",
        stderr(&out)
    );
    assert!(!home.log("brave").exists());
    assert!(!home.log("zen").exists());
}

#[tokio::test]
async fn open_with_an_unsupported_default_uses_the_first_installed_browser() {
    let home = Home::new().await;
    home.fake_browser("vivaldi", "vivaldi-stable.desktop");
    fs::write(
        home.path("config/mimeapps.list"),
        "[Default Applications]\nx-scheme-handler/https=vivaldi-stable.desktop\n",
    )
    .unwrap();

    let out = home.quiver(&["open", "Operations"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out).trim(),
        "opened \"Operations\" (2 tabs) in zen: vivaldi-stable is not supported"
    );
    assert_eq!(
        wait_for_lines(&home.log("zen"), 1)[0],
        format!("--new-window {}", URLS[1])
    );
    assert!(!home.log("vivaldi").exists());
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
async fn a_single_tab_is_counted_in_the_singular() {
    let home = Home::new().await;

    let added = home.quiver(&["add", "Solo", "a.example"]);
    zen_session(&home, &[&[("https://b.example/", "B")]]);
    let captured = home.quiver(&["capture", "One", "--browser", "zen"]);

    assert_eq!(stdout(&added), "\"Solo\" now has 1 tab\n");
    assert_eq!(stdout(&captured), "\"One\" now has 1 tab\n");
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

// --- capture ---

#[tokio::test]
async fn capture_saves_the_only_window_as_a_new_set_with_titles() {
    let home = Home::new().await;
    zen_session(
        &home,
        &[&[("https://a.example/", "A"), ("https://b.example/", "B")]],
    );

    let out = home.quiver(&["capture", "Research", "--browser", "zen"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("\"Research\" now has 2 tabs"),
        "{}",
        stdout(&out)
    );
    let sets = home.sets().await;
    let set = sets.iter().find(|s| s.name == "Research").unwrap();
    assert_eq!(urls(set), ["https://a.example/", "https://b.example/"]);
    assert_eq!(set.tabs[1].title.as_deref(), Some("B"));
    assert_eq!(set.target.browser, Some(BrowserKind::Zen));
    assert_eq!(set.target.profile, None);
}

#[tokio::test]
async fn capture_with_several_windows_lists_them_and_saves_nothing() {
    let home = Home::new().await;
    zen_session(
        &home,
        &[
            &[("https://a.example/", "Alpha")],
            &[
                ("https://b.example/", "Beta"),
                ("https://c.example/", "Gamma"),
            ],
        ],
    );

    let out = home.quiver(&["capture", "Research", "--browser", "zen"]);

    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("1  Alpha (1 tab)"), "{err}");
    assert!(err.contains("2  Beta (2 tabs)  [focused]"), "{err}");
    assert!(err.contains("--window"), "{err}");
    assert_eq!(home.sets().await.len(), 1);
}

#[tokio::test]
async fn capture_window_flag_picks_a_window_by_number() {
    let home = Home::new().await;
    zen_session(
        &home,
        &[
            &[("https://a.example/", "Alpha")],
            &[
                ("https://b.example/", "Beta"),
                ("https://c.example/", "Gamma"),
            ],
        ],
    );

    let out = home.quiver(&["capture", "Research", "--browser", "zen", "--window", "2"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let sets = home.sets().await;
    let set = sets.iter().find(|s| s.name == "Research").unwrap();
    assert_eq!(urls(set), ["https://b.example/", "https://c.example/"]);
}

#[tokio::test]
async fn capture_window_flag_out_of_range_is_an_error() {
    let home = Home::new().await;
    zen_session(&home, &[&[("https://a.example/", "Alpha")]]);

    let out = home.quiver(&["capture", "Research", "--browser", "zen", "--window", "3"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("no window 3"), "{}", stderr(&out));
    assert_eq!(home.sets().await.len(), 1);
}

#[tokio::test]
async fn capture_pins_the_profile_it_read() {
    let home = Home::new().await;
    zen_session(&home, &[&[("https://a.example/", "A")]]);

    let out = home.quiver(&[
        "capture",
        "Research",
        "--browser",
        "zen",
        "--profile",
        "main",
    ]);

    assert!(out.status.success(), "{}", stderr(&out));
    let sets = home.sets().await;
    let set = sets.iter().find(|s| s.name == "Research").unwrap();
    assert_eq!(set.target.profile.as_deref(), Some("main"));
}

#[tokio::test]
async fn capture_into_an_existing_set_name_is_refused() {
    let home = Home::new().await;
    zen_session(&home, &[&[("https://a.example/", "A")]]);

    let out = home.quiver(&["capture", "operations", "--browser", "zen"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("already exists"), "{}", stderr(&out));
    let sets = home.sets().await;
    assert_eq!(urls(&sets[0]), URLS);
}

#[tokio::test]
async fn capture_reads_brave_when_it_is_the_default_browser() {
    let home = Home::new().await;
    brave_session(
        &home,
        &[("https://a.example/", "A"), ("https://b.example/", "B")],
    );

    let out = home.quiver(&["capture", "Research"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let sets = home.sets().await;
    let set = sets.iter().find(|s| s.name == "Research").unwrap();
    assert_eq!(urls(set), ["https://a.example/", "https://b.example/"]);
    assert_eq!(set.tabs[1].title.as_deref(), Some("B"));
}

fn endpoint_id() -> String {
    iroh::SecretKey::generate().public().to_string()
}

#[tokio::test]
async fn peers_are_added_listed_and_removed() {
    let home = Home::new().await;
    let id = endpoint_id();

    let add = home.quiver(&[
        "peer",
        "add",
        &id,
        "--name",
        "Laptop",
        "--relay",
        "https://relay.example.com",
    ]);
    let list = home.quiver(&["peer", "list"]);
    let remove = home.quiver(&["peer", "remove", &id]);
    let after = home.quiver(&["peer", "list"]);

    assert!(add.status.success(), "{}", stderr(&add));
    let listed = String::from_utf8(list.stdout).unwrap();
    assert!(listed.contains(&id), "{listed}");
    assert!(listed.contains("Laptop"), "{listed}");
    assert!(listed.contains("https://relay.example.com/"), "{listed}");
    assert!(remove.status.success(), "{}", stderr(&remove));
    assert!(after.stdout.is_empty());
    assert!(home.store().await.peers().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_peer_needs_a_real_device_id() {
    let home = Home::new().await;

    let out = home.quiver(&["peer", "add", "not-an-id"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("device id"), "{}", stderr(&out));
    assert!(home.store().await.peers().await.unwrap().is_empty());
}

#[tokio::test]
async fn removing_an_unknown_peer_is_an_error() {
    let home = Home::new().await;

    let out = home.quiver(&["peer", "remove", &endpoint_id()]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("no such peer"), "{}", stderr(&out));
}

#[tokio::test]
async fn peer_commands_stay_out_of_the_help() {
    let home = Home::new().await;

    let out = home.quiver(&["--help"]);

    let help = String::from_utf8(out.stdout).unwrap();
    assert!(!help.contains("peer"), "{help}");
}

#[tokio::test]
async fn the_device_id_needs_a_keyring() {
    let home = Home::new().await;

    let out = home.quiver(&["peer", "id"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("keyring"), "{}", stderr(&out));
}

#[tokio::test]
async fn syncing_needs_sync_turned_on() {
    let home = Home::new().await;

    let out = home.quiver(&["peer", "sync"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("sync is off"), "{}", stderr(&out));
}

fn ticket() -> String {
    quiver_sync::PairTicket {
        id: iroh::SecretKey::generate().public(),
        relay: None,
        secret: quiver_sync::PairSecret::generate(),
    }
    .to_string()
}

#[tokio::test]
async fn pair_rejects_text_that_is_not_a_ticket() {
    let home = Home::new().await;

    let out = home.quiver(&["pair", "hello"]);

    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("not a Quiver pairing ticket"),
        "{}",
        stderr(&out)
    );
}

#[tokio::test]
async fn pairing_needs_sync_on() {
    let home = Home::new().await;

    let join = home.quiver(&["pair", &ticket()]);
    let invite = home.quiver(&["pair"]);

    for out in [join, invite] {
        assert!(!out.status.success());
        assert!(stderr(&out).contains("sync is off"), "{}", stderr(&out));
    }
    assert!(home.store().await.peers().await.unwrap().is_empty());
}

fn desktop_entry(home: &Home) -> PathBuf {
    home.path("data/applications/dev.pinya.Quiver.desktop")
}

fn svg_icon(home: &Home) -> PathBuf {
    home.path("data/icons/hicolor/scalable/apps/dev.pinya.Quiver.svg")
}

#[tokio::test]
async fn desktop_install_points_the_launcher_at_the_app_next_to_quiver() {
    let home = Home::new().await;
    let quiver = home.install_binaries();

    let out = home.run(&quiver, &["desktop", "install"], "");

    assert!(out.status.success(), "{out:?}");
    let entry = fs::read_to_string(desktop_entry(&home)).unwrap();
    let exec = format!("Exec=\"{}\"", home.path("install/quiver-app").display());
    assert!(
        entry.lines().any(|l| l == exec),
        "{exec} missing from:\n{entry}"
    );
    assert!(svg_icon(&home).exists());
}

#[tokio::test]
async fn desktop_install_needs_the_app_next_to_quiver() {
    let home = Home::new().await;
    let quiver = home.install_binaries();
    fs::remove_file(home.path("install/quiver-app")).unwrap();

    let out = home.run(&quiver, &["desktop", "install"], "");

    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("quiver-app"),
        "{out:?}"
    );
    assert!(!desktop_entry(&home).exists());
}

#[tokio::test]
async fn desktop_remove_takes_the_app_out_of_the_launcher() {
    let home = Home::new().await;
    let quiver = home.install_binaries();
    home.run(&quiver, &["desktop", "install"], "");

    let out = home.run(&quiver, &["desktop", "remove"], "");

    assert!(out.status.success(), "{out:?}");
    assert!(!desktop_entry(&home).exists());
    assert!(!svg_icon(&home).exists());
    assert!(home.path("install/quiver-app").exists(), "the app stays");
}

#[tokio::test]
async fn uninstall_removes_the_programs_and_launcher_entry_but_keeps_the_sets() {
    let home = Home::new().await;
    let quiver = home.install_binaries();
    home.run(&quiver, &["desktop", "install"], "");

    let out = home.run(&quiver, &["uninstall"], "");

    assert!(out.status.success(), "{out:?}");
    assert!(!home.path("install/quiver").exists());
    assert!(!home.path("install/quiver-app").exists());
    assert!(!desktop_entry(&home).exists());
    assert!(!svg_icon(&home).exists());
    assert_eq!(home.sets().await.len(), 1, "the sets are kept");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let sets = home.path("data/quiver").display().to_string();
    assert!(stdout.contains(&sets), "says where the sets are: {stdout}");
}

#[tokio::test]
async fn uninstall_purge_also_removes_the_sets() {
    let home = Home::new().await;
    let quiver = home.install_binaries();

    let out = home.run(&quiver, &["uninstall", "--purge"], "");

    // No keyring is reachable in tests: that is a warning, not a failure.
    assert!(out.status.success(), "{out:?}");
    assert!(!home.path("install/quiver").exists());
    assert!(!home.path("data/quiver").exists());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("keyring"),
        "{out:?}"
    );
}

// --- conflicts ---

/// Sends every set `from` holds to `to`, as a sync would.
async fn send(from: &Store, to: &Store) {
    for (id, _) in from.clocks().await.unwrap() {
        let replica = from.replica(id).await.unwrap().unwrap();
        to.merge(&replica).await.unwrap();
    }
}

/// Renames `Operations` here and, differently, on another device, then
/// syncs. Returns the set's id.
async fn clashing_renames(home: &Home) -> Uuid {
    let here = home.store().await;
    let there = Store::open_in_memory().await.unwrap();
    send(&here, &there).await;
    let mut set = home.sets().await.remove(0);
    let id = set.id;
    set.name = "Ops here".into();
    here.update(&set).await.unwrap();
    let mut theirs = there.get(id).await.unwrap().unwrap();
    theirs.name = "Ops there".into();
    there.update(&theirs).await.unwrap();
    send(&there, &here).await;
    id
}

fn short(id: Uuid) -> String {
    id.to_string()[..8].to_owned()
}

#[tokio::test]
async fn conflicts_with_none_says_so() {
    let home = Home::new().await;

    let out = home.quiver(&["conflicts"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "No conflicts.\n");
}

#[tokio::test]
async fn conflicts_lists_each_value_both_devices_changed() {
    let home = Home::new().await;
    let id = clashing_renames(&home).await;

    let out = home.quiver(&["conflicts"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains(&format!("{}  Ops here", short(id))), "{text}");
    assert!(
        text.contains(r#"name: "Ops here" here, "Ops there" on another device"#),
        "{text}"
    );
    assert!(text.contains("quiver conflicts resolve"), "{text}");
}

#[tokio::test]
async fn a_set_deleted_here_and_edited_elsewhere_is_listed() {
    let home = Home::new().await;
    let here = home.store().await;
    let there = Store::open_in_memory().await.unwrap();
    send(&here, &there).await;
    let set = home.sets().await.remove(0);
    here.delete(set.id).await.unwrap();
    let mut theirs = there.get(set.id).await.unwrap().unwrap();
    theirs.name = "Still needed".into();
    there.update(&theirs).await.unwrap();
    send(&there, &here).await;

    let out = home.quiver(&["conflicts"]);

    let text = stdout(&out);
    assert!(
        text.contains("deleted here, edited on another device"),
        "{text}"
    );
}

#[tokio::test]
async fn resolve_theirs_shows_their_version_and_settles_it() {
    let home = Home::new().await;
    let id = clashing_renames(&home).await;

    let out = home.quiver(&["conflicts", "resolve", &short(id), "--theirs"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(home.sets().await[0].name, "Ops there");
    assert!(home.store().await.conflicts().await.unwrap().is_empty());
}

#[tokio::test]
async fn resolve_mine_keeps_this_devices_version() {
    let home = Home::new().await;
    let id = clashing_renames(&home).await;

    let out = home.quiver(&["conflicts", "resolve", &id.to_string(), "--mine"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(home.sets().await[0].name, "Ops here");
    assert!(home.store().await.conflicts().await.unwrap().is_empty());
}

#[tokio::test]
async fn resolve_both_keeps_mine_and_saves_theirs_as_a_new_set() {
    let home = Home::new().await;
    let id = clashing_renames(&home).await;

    let out = home.quiver(&["conflicts", "resolve", &short(id), "--both"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("Saved their version as \"Ops there\""));
    let names: Vec<String> = home.sets().await.into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["Ops here", "Ops there"]);
}

#[tokio::test]
async fn resolve_needs_exactly_one_choice() {
    let home = Home::new().await;
    let id = clashing_renames(&home).await;

    for args in [vec![], vec!["--mine", "--theirs"]] {
        let mut all = vec!["conflicts", "resolve"];
        let id = short(id);
        all.push(&id);
        all.extend(args);
        let out = home.quiver(&all);
        assert!(!out.status.success(), "{all:?} succeeded");
    }
    assert_eq!(home.store().await.conflicts().await.unwrap().len(), 1);
}

#[tokio::test]
async fn resolve_an_id_with_no_conflict_fails_with_a_message() {
    let home = Home::new().await;

    let out = home.quiver(&["conflicts", "resolve", "deadbeef", "--mine"]);

    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("no set with conflicts matches \"deadbeef\""),
        "{}",
        stderr(&out)
    );
}
