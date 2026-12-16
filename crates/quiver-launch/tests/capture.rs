//! Capture against fake Firefox and Zen profiles with hand-written session
//! files in the `mozlz4` format the browsers use.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use quiver_core::{BrowserKind, LaunchTarget};
use quiver_launch::{Environment, Error, Window, WindowWait, capture};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    dir: TempDir,
    env: Environment,
}

impl Fixture {
    /// A home with Firefox and Zen installed (fake binaries) and no profiles.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for sub in ["bin", "config", "data/applications", "home"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        for name in ["firefox", "zen", "brave"] {
            let bin = root.join("bin").join(name);
            fs::write(&bin, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let env = Environment {
            home: root.join("home"),
            config_home: root.join("config"),
            config_dirs: vec![],
            data_home: root.join("data"),
            data_dirs: vec![],
            path: vec![root.join("bin")],
            desktops: vec![],
            window_wait: WindowWait::Fixed(Duration::ZERO),
        };
        Self { dir, env }
    }

    fn firefox_root(&self) -> PathBuf {
        self.env.config_home.join("mozilla/firefox")
    }

    fn zen_root(&self) -> PathBuf {
        self.env.home.join(".zen")
    }

    /// Writes `profiles.ini` in `root` with relative profiles of these names.
    /// Each lives in `<root>/<name>.dir`.
    fn profiles(&self, root: &Path, names: &[&str]) -> Vec<PathBuf> {
        fs::create_dir_all(root).unwrap();
        let mut ini = String::from("[General]\nStartWithLastProfile=1\nVersion=2\n\n");
        let mut dirs = Vec::new();
        for (i, name) in names.iter().enumerate() {
            ini.push_str(&format!(
                "[Profile{i}]\nName={name}\nIsRelative=1\nPath={name}.dir\nDefault=0\n\n"
            ));
            let dir = root.join(format!("{name}.dir"));
            fs::create_dir_all(&dir).unwrap();
            dirs.push(dir);
        }
        ini.push_str("[Install4F96D1932A9F858E]\nDefault=nothing\nLocked=1\n");
        fs::write(root.join("profiles.ini"), ini).unwrap();
        dirs
    }

    fn set_default(&self, id: &str, bin: &str) {
        let exec = self.dir.path().join("bin").join(bin);
        fs::write(
            self.dir.path().join("data/applications").join(id),
            format!(
                "[Desktop Entry]\nType=Application\nExec={} %u\n",
                exec.display()
            ),
        )
        .unwrap();
        fs::write(
            self.env.config_home.join("mimeapps.list"),
            format!("[Default Applications]\nx-scheme-handler/https={id}\n"),
        )
        .unwrap();
    }
}

/// Writes `session` as `<profile>/<rel>` in `mozlz4` format: magic,
/// little-endian decompressed size, one LZ4 block.
fn write_session(profile: &Path, rel: &str, session: &Value) -> PathBuf {
    let path = profile.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let raw = serde_json::to_vec(session).unwrap();
    let mut bytes = b"mozLz40\0".to_vec();
    bytes.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&lz4_flex::block::compress(&raw));
    fs::write(&path, bytes).unwrap();
    path
}

const RECOVERY: &str = "sessionstore-backups/recovery.jsonlz4";
const SHUTDOWN: &str = "sessionstore.jsonlz4";

fn tab(url: &str, title: &str) -> Value {
    json!({ "entries": [{ "url": url, "title": title }], "index": 1 })
}

fn session(windows: Vec<Vec<Value>>, selected_window: usize) -> Value {
    let windows: Vec<Value> = windows
        .into_iter()
        .map(|tabs| json!({ "tabs": tabs, "selected": 1 }))
        .collect();
    json!({ "version": ["sessionrestore", 1], "windows": windows, "selectedWindow": selected_window })
}

fn set_mtime(path: &Path, age: Duration) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
}

fn pinned(kind: BrowserKind, profile: Option<&str>) -> LaunchTarget {
    LaunchTarget {
        browser: Some(kind),
        profile: profile.map(str::to_owned),
    }
}

fn urls(window: &Window) -> Vec<&str> {
    window.tabs.iter().map(|t| t.url.as_str()).collect()
}

#[test]
fn firefox_windows_are_read_with_tabs_in_order() {
    let fx = Fixture::new();
    let [profile] = fx
        .profiles(&fx.firefox_root(), &["main"])
        .try_into()
        .unwrap();
    write_session(
        &profile,
        RECOVERY,
        &session(
            vec![
                vec![
                    tab("https://a.example/", "A"),
                    tab("https://b.example/", "B"),
                ],
                vec![tab("https://c.example/", "C")],
            ],
            2,
        ),
    );

    let windows = capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap();

    assert_eq!(windows.len(), 2);
    assert_eq!(
        urls(&windows[0]),
        ["https://a.example/", "https://b.example/"]
    );
    assert_eq!(windows[0].tabs[1].title.as_deref(), Some("B"));
    assert_eq!(
        windows[0]
            .tabs
            .iter()
            .map(|t| t.position)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(windows[0].title, "A");
    assert!(!windows[0].focused);
    assert_eq!(urls(&windows[1]), ["https://c.example/"]);
    assert!(windows[1].focused);
}

#[test]
fn each_tab_contributes_its_current_history_entry() {
    let fx = Fixture::new();
    let [profile] = fx
        .profiles(&fx.firefox_root(), &["main"])
        .try_into()
        .unwrap();
    let back = json!({
        "entries": [
            { "url": "https://old.example/", "title": "Old" },
            { "url": "https://now.example/", "title": "Now" },
            { "url": "https://forward.example/", "title": "Forward" }
        ],
        "index": 2
    });
    write_session(&profile, RECOVERY, &session(vec![vec![back]], 1));

    let windows = capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap();

    assert_eq!(urls(&windows[0]), ["https://now.example/"]);
    assert_eq!(windows[0].title, "Now");
}

#[test]
fn window_title_is_the_selected_tab() {
    let fx = Fixture::new();
    let [profile] = fx
        .profiles(&fx.firefox_root(), &["main"])
        .try_into()
        .unwrap();
    let mut data = session(
        vec![vec![
            tab("https://a.example/", "A"),
            tab("https://b.example/", "B"),
        ]],
        1,
    );
    data["windows"][0]["selected"] = json!(2);
    write_session(&profile, RECOVERY, &data);

    let windows = capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap();

    assert_eq!(windows[0].title, "B");
}

#[test]
fn browser_pages_and_zen_placeholder_tabs_are_skipped() {
    let fx = Fixture::new();
    let [profile] = fx.profiles(&fx.zen_root(), &["main"]).try_into().unwrap();
    let mut empty = tab("about:blank", "");
    empty["zenIsEmpty"] = json!(true);
    write_session(
        &profile,
        RECOVERY,
        &session(
            vec![
                vec![
                    empty,
                    tab("about:newtab", "New Tab"),
                    tab("https://a.example/", "A"),
                    tab("moz-extension://abc/page.html", "Ext"),
                    tab("file:///tmp/notes.html", "Notes"),
                ],
                vec![tab("about:preferences", "Settings")],
            ],
            1,
        ),
    );

    let windows = capture(&fx.env, &pinned(BrowserKind::Zen, None)).unwrap();

    assert_eq!(windows.len(), 1, "a window with no web pages is dropped");
    assert_eq!(
        urls(&windows[0]),
        ["https://a.example/", "file:///tmp/notes.html"]
    );
}

#[test]
fn the_newer_of_the_running_and_shutdown_session_files_wins() {
    let fx = Fixture::new();
    let [profile] = fx
        .profiles(&fx.firefox_root(), &["main"])
        .try_into()
        .unwrap();
    let old = write_session(
        &profile,
        RECOVERY,
        &session(vec![vec![tab("https://running.example/", "R")]], 1),
    );
    set_mtime(&old, Duration::from_secs(600));
    write_session(
        &profile,
        SHUTDOWN,
        &session(vec![vec![tab("https://closed.example/", "C")]], 1),
    );

    let windows = capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap();

    assert_eq!(urls(&windows[0]), ["https://closed.example/"]);
}

#[test]
fn without_a_profile_the_most_recently_saved_one_is_used() {
    let fx = Fixture::new();
    let [work, play] = fx
        .profiles(&fx.firefox_root(), &["work", "play"])
        .try_into()
        .unwrap();
    let stale = write_session(
        &work,
        RECOVERY,
        &session(vec![vec![tab("https://work.example/", "W")]], 1),
    );
    set_mtime(&stale, Duration::from_secs(600));
    write_session(
        &play,
        RECOVERY,
        &session(vec![vec![tab("https://play.example/", "P")]], 1),
    );

    let windows = capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap();

    assert_eq!(urls(&windows[0]), ["https://play.example/"]);
}

#[test]
fn a_named_profile_is_read_even_when_another_is_newer() {
    let fx = Fixture::new();
    let [work, play] = fx
        .profiles(&fx.firefox_root(), &["work", "play"])
        .try_into()
        .unwrap();
    let stale = write_session(
        &work,
        RECOVERY,
        &session(vec![vec![tab("https://work.example/", "W")]], 1),
    );
    set_mtime(&stale, Duration::from_secs(600));
    write_session(
        &play,
        RECOVERY,
        &session(vec![vec![tab("https://play.example/", "P")]], 1),
    );

    let windows = capture(&fx.env, &pinned(BrowserKind::Firefox, Some("work"))).unwrap();

    assert_eq!(urls(&windows[0]), ["https://work.example/"]);
}

#[test]
fn an_unknown_profile_is_rejected() {
    let fx = Fixture::new();
    fx.profiles(&fx.firefox_root(), &["work"]);

    let err = capture(&fx.env, &pinned(BrowserKind::Firefox, Some("nope"))).unwrap_err();

    assert!(
        matches!(&err, Error::UnknownProfile { requested, available, .. }
            if requested == "nope" && available == &["work"]),
        "{err:?}"
    );
}

#[test]
fn the_default_browser_is_used_when_none_is_pinned() {
    let fx = Fixture::new();
    fx.set_default("zen.desktop", "zen");
    let [profile] = fx.profiles(&fx.zen_root(), &["main"]).try_into().unwrap();
    write_session(
        &profile,
        RECOVERY,
        &session(vec![vec![tab("https://zen.example/", "Z")]], 1),
    );

    let windows = capture(&fx.env, &LaunchTarget::default()).unwrap();

    assert_eq!(urls(&windows[0]), ["https://zen.example/"]);
}

#[test]
fn a_profile_without_a_session_file_is_reported() {
    let fx = Fixture::new();
    fx.profiles(&fx.firefox_root(), &["main"]);

    let err = capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap_err();

    assert!(
        matches!(
            &err,
            Error::NoSession {
                browser: BrowserKind::Firefox,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn a_corrupt_session_file_is_reported_not_panicked_on() {
    let fx = Fixture::new();
    let [profile] = fx
        .profiles(&fx.firefox_root(), &["main"])
        .try_into()
        .unwrap();
    let path = profile.join(RECOVERY);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for bytes in [
        b"not a session".to_vec(),
        b"mozLz40\0\xff\xff\xff\x7f\x01\x02".to_vec(),
    ] {
        fs::write(&path, &bytes).unwrap();

        let err = capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap_err();

        assert!(
            matches!(&err, Error::BadSession { path: p, .. } if p == &path),
            "{err:?}"
        );
    }
}

#[test]
fn capture_files_are_never_modified() {
    let fx = Fixture::new();
    let [profile] = fx
        .profiles(&fx.firefox_root(), &["main"])
        .try_into()
        .unwrap();
    let path = write_session(
        &profile,
        RECOVERY,
        &session(vec![vec![tab("https://a.example/", "A")]], 1),
    );
    set_mtime(&path, Duration::from_secs(60));
    let before = (
        fs::read(&path).unwrap(),
        fs::metadata(&path).unwrap().modified().unwrap(),
    );

    capture(&fx.env, &pinned(BrowserKind::Firefox, None)).unwrap();

    let after = (
        fs::read(&path).unwrap(),
        fs::metadata(&path).unwrap().modified().unwrap(),
    );
    assert_eq!(before, after);
}

#[test]
fn browsers_without_a_session_reader_are_not_supported() {
    let fx = Fixture::new();
    let other = BrowserKind::Other("epiphany".into());

    let err = capture(&fx.env, &pinned(other.clone(), None)).unwrap_err();

    assert!(
        matches!(&err, Error::CaptureUnsupported(kind) if kind == &other),
        "{err:?}"
    );
}
