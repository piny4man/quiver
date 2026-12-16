//! Capture against a fake Brave profile with hand-written session files in
//! Chromium's SNSS format: a `SNSS` header, then length-prefixed commands
//! that the browser replays to rebuild its windows.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use quiver_core::{BrowserKind, LaunchTarget};
use quiver_launch::{Environment, Error, Window, WindowWait, capture};
use serde_json::json;
use tempfile::TempDir;

struct Fixture {
    _dir: TempDir,
    env: Environment,
}

impl Fixture {
    /// A home with Brave installed (fake binary) and these profiles, given
    /// as `(directory, display name)`.
    fn new(profiles: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for sub in ["bin", "config", "data/applications", "home"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        let bin = root.join("bin/brave");
        fs::write(&bin, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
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
        let fx = Self { _dir: dir, env };
        let cache: serde_json::Map<String, serde_json::Value> = profiles
            .iter()
            .map(|(dir, name)| {
                fs::create_dir_all(fx.root().join(dir)).unwrap();
                (dir.to_string(), json!({ "name": name }))
            })
            .collect();
        fs::write(
            fx.root().join("Local State"),
            json!({ "profile": { "info_cache": cache } }).to_string(),
        )
        .unwrap();
        fx
    }

    fn root(&self) -> PathBuf {
        self.env.config_home.join("BraveSoftware/Brave-Browser")
    }

    /// Writes `snss` as `<profile>/Sessions/<file>`.
    fn write(&self, profile: &str, file: &str, snss: Snss) -> PathBuf {
        let path = self.root().join(profile).join("Sessions").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, snss.bytes).unwrap();
        path
    }
}

/// A `base::Pickle`: a `u32` payload size, then 4-byte aligned fields.
#[derive(Default)]
struct Pickle(Vec<u8>);

impl Pickle {
    fn int(mut self, value: i32) -> Self {
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    fn bytes(mut self, len: usize, data: &[u8]) -> Self {
        self.0.extend_from_slice(&(len as i32).to_le_bytes());
        self.0.extend_from_slice(data);
        while !self.0.len().is_multiple_of(4) {
            self.0.push(0);
        }
        self
    }

    fn string(self, value: &str) -> Self {
        self.bytes(value.len(), value.as_bytes())
    }

    fn string16(self, value: &str) -> Self {
        let units: Vec<u16> = value.encode_utf16().collect();
        let data: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        self.bytes(units.len(), &data)
    }

    fn finish(self) -> Vec<u8> {
        let mut out = (self.0.len() as u32).to_le_bytes().to_vec();
        out.extend(self.0);
        out
    }
}

fn ints(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A session file as Chromium writes it: header, initial-state marker, then
/// commands in the order given.
struct Snss {
    bytes: Vec<u8>,
}

impl Snss {
    fn new() -> Self {
        Self::with_version(3).command(255, &[])
    }

    fn with_version(version: i32) -> Self {
        let mut bytes = b"SNSS".to_vec();
        bytes.extend_from_slice(&version.to_le_bytes());
        Self { bytes }
    }

    fn command(mut self, id: u8, contents: &[u8]) -> Self {
        self.bytes
            .extend_from_slice(&(contents.len() as u16 + 1).to_le_bytes());
        self.bytes.push(id);
        self.bytes.extend_from_slice(contents);
        self
    }

    /// A normal browser window, with the commands Chromium writes when it
    /// opens one.
    fn window(self, window: i32) -> Self {
        self.command(9, &ints(&[window, 0]))
    }

    fn window_type(self, window: i32, kind: i32) -> Self {
        self.command(9, &ints(&[window, kind]))
    }

    /// A tab in `window` at visual `index`, showing `url`.
    fn tab(self, window: i32, tab: i32, index: i32, url: &str, title: &str) -> Self {
        self.command(0, &ints(&[window, tab]))
            .command(2, &ints(&[tab, index]))
            .navigation(tab, 0, url, title)
            .command(7, &ints(&[tab, 0]))
    }

    fn navigation(self, tab: i32, index: i32, url: &str, title: &str) -> Self {
        let pickle = Pickle::default()
            .int(tab)
            .int(index)
            .string(url)
            .string16(title)
            .string("")
            .int(0)
            .finish();
        self.command(6, &pickle)
    }

    fn selected_navigation(self, tab: i32, index: i32) -> Self {
        self.command(7, &ints(&[tab, index]))
    }

    fn selected_tab(self, window: i32, index: i32) -> Self {
        self.command(8, &ints(&[window, index]))
    }

    fn active_window(self, window: i32) -> Self {
        self.command(20, &ints(&[window]))
    }

    /// `ClosedPayload`: the id, 4 bytes of padding, an `i64` close time.
    fn closed(self, id: u8, closed: i32) -> Self {
        let mut payload = ints(&[closed, 0]);
        payload.extend_from_slice(&0i64.to_le_bytes());
        self.command(id, &payload)
    }

    fn tab_closed(self, tab: i32) -> Self {
        self.closed(16, tab)
    }

    fn window_closed(self, window: i32) -> Self {
        self.closed(17, window)
    }

    fn pruned(self, tab: i32, index: i32, count: i32) -> Self {
        self.command(24, &ints(&[tab, index, count]))
    }
}

fn set_mtime(path: &Path, age: Duration) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
}

fn brave(profile: Option<&str>) -> LaunchTarget {
    LaunchTarget {
        browser: Some(BrowserKind::Brave),
        profile: profile.map(str::to_owned),
    }
}

fn urls(window: &Window) -> Vec<&str> {
    window.tabs.iter().map(|t| t.url.as_str()).collect()
}

fn one_tab(url: &str) -> Snss {
    Snss::new().window(1).tab(1, 10, 0, url, "")
}

#[test]
fn brave_windows_are_read_with_tabs_in_visual_order() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    fx.write(
        "Default",
        "Session_13441636758672565",
        Snss::new()
            .window(2)
            .tab(2, 20, 0, "https://two.example/", "Two")
            .window(1)
            .tab(1, 11, 1, "https://b.example/", "B")
            .tab(1, 10, 0, "https://a.example/", "A")
            .tab(1, 12, 2, "https://c.example/", "C")
            .selected_tab(1, 1)
            .active_window(2),
    );

    let windows = capture(&fx.env, &brave(None)).unwrap();

    assert_eq!(windows.len(), 2);
    assert_eq!(
        urls(&windows[0]),
        [
            "https://a.example/",
            "https://b.example/",
            "https://c.example/"
        ]
    );
    let positions: Vec<u32> = windows[0].tabs.iter().map(|t| t.position).collect();
    assert_eq!(positions, [0, 1, 2]);
    assert_eq!(windows[0].tabs[0].title.as_deref(), Some("A"));
    assert_eq!(windows[0].title, "B");
    assert!(!windows[0].focused);
    assert_eq!(urls(&windows[1]), ["https://two.example/"]);
    assert!(windows[1].focused);
}

#[test]
fn each_tab_contributes_its_current_history_entry() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    fx.write(
        "Default",
        "Session_1",
        Snss::new()
            .window(1)
            .tab(1, 10, 0, "https://first.example/", "First")
            .navigation(10, 1, "https://second.example/", "Second")
            .navigation(10, 2, "https://third.example/", "Third")
            .selected_navigation(10, 1)
            // Reloading entry 1 rewrites it in place.
            .navigation(10, 1, "https://second.example/#reloaded", "Second again"),
    );

    let windows = capture(&fx.env, &brave(None)).unwrap();

    assert_eq!(urls(&windows[0]), ["https://second.example/#reloaded"]);
    assert_eq!(windows[0].tabs[0].title.as_deref(), Some("Second again"));
}

#[test]
fn pruned_history_moves_the_current_entry_back() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    fx.write(
        "Default",
        "Session_1",
        Snss::new()
            .window(1)
            .tab(1, 10, 0, "https://a.example/", "")
            .navigation(10, 1, "https://b.example/", "")
            .navigation(10, 2, "https://c.example/", "")
            .selected_navigation(10, 2)
            // Entries 1 and 2 are dropped; the tab is back on entry 0.
            .pruned(10, 1, 2),
    );

    let windows = capture(&fx.env, &brave(None)).unwrap();

    assert_eq!(urls(&windows[0]), ["https://a.example/"]);
}

#[test]
fn closed_tabs_and_windows_are_left_out() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    fx.write(
        "Default",
        "Session_1",
        Snss::new()
            .window(1)
            .tab(1, 10, 0, "https://kept.example/", "")
            .tab(1, 11, 1, "https://closed-tab.example/", "")
            .tab_closed(11)
            .window(2)
            .tab(2, 20, 0, "https://closed-window.example/", "")
            .window_closed(2),
    );

    let windows = capture(&fx.env, &brave(None)).unwrap();

    assert_eq!(windows.len(), 1);
    assert_eq!(urls(&windows[0]), ["https://kept.example/"]);
}

#[test]
fn popups_app_windows_and_browser_pages_are_skipped() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    fx.write(
        "Default",
        "Session_1",
        Snss::new()
            .window(1)
            .tab(1, 10, 0, "brave://newtab/", "New Tab")
            .tab(1, 11, 1, "https://web.example/", "Web")
            .tab(1, 12, 2, "chrome-extension://abc/page.html", "")
            .tab(1, 13, 3, "file:///home/me/notes.html", "Notes")
            .window_type(2, 1)
            .tab(2, 20, 0, "https://popup.example/", "")
            .window_type(3, 2)
            .tab(3, 30, 0, "https://app.example/", "")
            .window(4)
            .tab(4, 40, 0, "brave://settings/", ""),
    );

    let windows = capture(&fx.env, &brave(None)).unwrap();

    assert_eq!(windows.len(), 1);
    assert_eq!(
        urls(&windows[0]),
        ["https://web.example/", "file:///home/me/notes.html"]
    );
    assert_eq!(windows[0].title, "Web");
}

#[test]
fn the_newest_session_file_across_profiles_wins() {
    let fx = Fixture::new(&[("Default", "Person 1"), ("Profile 1", "Work")]);
    let old = fx.write(
        "Default",
        "Session_13441200781681089",
        one_tab("https://old.example/"),
    );
    set_mtime(&old, Duration::from_secs(600));
    let tabs = fx.write(
        "Default",
        "Tabs_13441621258062265",
        one_tab("https://closed-tabs-file.example/"),
    );
    set_mtime(&tabs, Duration::from_secs(1));
    let current = fx.write(
        "Profile 1",
        "Session_13441636812425801",
        one_tab("https://current.example/"),
    );
    set_mtime(&current, Duration::from_secs(60));

    let windows = capture(&fx.env, &brave(None)).unwrap();

    assert_eq!(urls(&windows[0]), ["https://current.example/"]);
}

#[test]
fn a_profile_is_chosen_by_display_name_or_directory() {
    let fx = Fixture::new(&[("Default", "Person 1"), ("Profile 1", "Work")]);
    let work = fx.write("Profile 1", "Session_1", one_tab("https://work.example/"));
    set_mtime(&work, Duration::from_secs(600));
    fx.write("Default", "Session_2", one_tab("https://home.example/"));

    for name in ["Work", "Profile 1"] {
        let windows = capture(&fx.env, &brave(Some(name))).unwrap();

        assert_eq!(urls(&windows[0]), ["https://work.example/"], "{name}");
    }
}

#[test]
fn an_unknown_profile_is_rejected() {
    let fx = Fixture::new(&[("Default", "Person 1"), ("Profile 1", "Work")]);

    let err = capture(&fx.env, &brave(Some("nope"))).unwrap_err();

    assert!(
        matches!(&err, Error::UnknownProfile { requested, available, .. }
            if requested == "nope" && available == &["Person 1", "Work"]),
        "{err:?}"
    );
}

#[test]
fn a_profile_without_a_session_file_is_reported() {
    let fx = Fixture::new(&[("Default", "Person 1")]);

    let err = capture(&fx.env, &brave(None)).unwrap_err();

    assert!(
        matches!(
            &err,
            Error::NoSession {
                browser: BrowserKind::Brave
            }
        ),
        "{err:?}"
    );
}

#[test]
fn a_session_cut_off_mid_write_keeps_the_commands_before_it() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    let mut snss = one_tab("https://a.example/");
    // A command header that promises more bytes than follow.
    snss.bytes.extend_from_slice(&[40, 0, 6, 1, 2]);
    fx.write("Default", "Session_1", snss);

    let windows = capture(&fx.env, &brave(None)).unwrap();

    assert_eq!(urls(&windows[0]), ["https://a.example/"]);
}

#[test]
fn unreadable_session_files_are_reported_not_panicked_on() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    let cases: [(&str, Vec<u8>); 3] = [
        ("signature", b"not a session".to_vec()),
        ("encrypted", Snss::with_version(5).bytes),
        (
            "malformed",
            Snss::new()
                .command(6, &Pickle::default().int(10).int(0).finish())
                .bytes,
        ),
    ];
    for (expected, bytes) in cases {
        let path = fx.root().join("Default/Sessions/Session_1");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &bytes).unwrap();

        let err = capture(&fx.env, &brave(None)).unwrap_err();

        assert!(
            matches!(&err, Error::BadSession { path: p, reason }
                if p == &path && reason.contains(expected)),
            "{expected}: {err:?}"
        );
    }
}

#[test]
fn session_files_are_never_modified() {
    let fx = Fixture::new(&[("Default", "Person 1")]);
    let path = fx.write("Default", "Session_1", one_tab("https://a.example/"));
    set_mtime(&path, Duration::from_secs(60));
    let before = (
        fs::read(&path).unwrap(),
        fs::metadata(&path).unwrap().modified().unwrap(),
    );

    capture(&fx.env, &brave(None)).unwrap();

    let after = (
        fs::read(&path).unwrap(),
        fs::metadata(&path).unwrap().modified().unwrap(),
    );
    assert_eq!(before, after);
}
