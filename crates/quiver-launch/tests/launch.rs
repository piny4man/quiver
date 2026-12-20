//! End-to-end launches against fake browsers. Each fake is a shell script that
//! records its arguments, one file per call, so no real browser is started.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use chrono::Utc;
use quiver_core::{BrowserKind, DeviceId, LaunchSettings, LaunchTarget, TabEntry, TabSet};
use quiver_launch::{DetectedBrowser, Environment, Error, Launched, WindowWait};
use tempfile::TempDir;
use url::Url;

/// Tests run on parallel threads. A fork in one test can inherit another
/// test's half-written fake program, and exec of that file then fails with
/// ETXTBSY. Writers take this lock exclusively; launches share it.
static EXEC_LOCK: RwLock<()> = RwLock::new(());

fn launch(env: &Environment, set: &TabSet) -> Result<DetectedBrowser, Error> {
    launch_with(env, set, LaunchSettings::default()).map(|launched| launched.browser)
}

fn launch_with(
    env: &Environment,
    set: &TabSet,
    settings: LaunchSettings,
) -> Result<Launched, Error> {
    let _shared = EXEC_LOCK.read().unwrap_or_else(|e| e.into_inner());
    quiver_launch::launch(env, set, &settings)
}

const XDG_OPEN: LaunchSettings = LaunchSettings {
    xdg_open_fallback: true,
};

const URLS: [&str; 3] = [
    "https://one.example/",
    "https://two.example/",
    "https://three.example/",
];

struct Fixture {
    dir: TempDir,
    env: Environment,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for sub in ["bin", "log", "config", "data/applications", "home"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        let env = Environment {
            home: root.join("home"),
            config_home: root.join("config"),
            config_dirs: vec![],
            data_home: root.join("data"),
            data_dirs: vec![],
            path: vec![root.join("bin")],
            desktops: vec![],
            window_wait: WindowWait::Fixed(Duration::from_millis(200)),
        };
        Self { dir, env }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// Writes an executable that logs `<name>` and its arguments, one per line.
    fn fake_program(&self, path: &Path) -> PathBuf {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let log = self.root().join("log");
        let script = format!(
            "#!/bin/sh\nf=\"{log}/$(date +%s%N)-$$\"\n{{ echo {name}; for a in \"$@\"; do echo \"$a\"; done; }} > \"$f.tmp\"\nmv \"$f.tmp\" \"$f\"\n",
            log = log.display(),
        );
        self.script(path, &script);
        path.to_path_buf()
    }

    /// Writes an executable shell script, under the exec lock.
    fn script(&self, path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _exclusive = EXEC_LOCK.write().unwrap_or_else(|e| e.into_inner());
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A fake `hyprctl` for `clients -j` and `activewindow -j`. Each state is
    /// `(calls, clients, active)`: once `calls` browser calls are logged,
    /// Hyprland reports those client addresses and that focused window. A
    /// client written `0xa:zen` has the window class `zen`.
    fn hyprland(&mut self, timeout: Duration, states: &[(usize, &[&str], &str)]) {
        let hypr = self.root().join("hypr");
        fs::create_dir_all(&hypr).unwrap();
        for (calls, clients, active) in states {
            let list: Vec<String> = clients
                .iter()
                .map(|a| match a.split_once(':') {
                    Some((a, class)) => format!(r#"{{"address":"{a}","class":"{class}"}}"#),
                    None => format!(r#"{{"address":"{a}","class":"other"}}"#),
                })
                .collect();
            fs::write(
                hypr.join(format!("{calls}-clients")),
                format!("[{}]", list.join(",")),
            )
            .unwrap();
            fs::write(
                hypr.join(format!("{calls}-activewindow")),
                format!(r#"{{"address":"{active}"}}"#),
            )
            .unwrap();
        }
        let body = format!(
            "#!/bin/sh\nn=$(ls \"{log}\" | grep -vc '\\.tmp$')\nwhile [ \"$n\" -ge 0 ]; do\n  f=\"{hypr}/$n-$1\"\n  if [ -f \"$f\" ]; then cat \"$f\"; exit 0; fi\n  n=$((n-1))\ndone\nexit 1\n",
            log = self.root().join("log").display(),
            hypr = hypr.display(),
        );
        self.script(&self.root().join("bin/hyprctl"), &body);
        self.env.window_wait = WindowWait::Hyprland { timeout };
    }

    fn fake_bin(&self, name: &str) -> PathBuf {
        self.fake_program(&self.root().join("bin").join(name))
    }

    fn desktop(&self, id: &str, exec: &str) {
        let body = format!("[Desktop Entry]\nType=Application\nName={id}\nExec={exec}\n");
        fs::write(self.root().join("data/applications").join(id), body).unwrap();
    }

    fn set_default(&self, id: &str) {
        let body = format!(
            "[Default Applications]\ntext/html={id}\nx-scheme-handler/http={id}\nx-scheme-handler/https={id}\n"
        );
        fs::write(self.root().join("config/mimeapps.list"), body).unwrap();
    }

    /// Waits for `count` calls and returns them in call order.
    fn calls(&self, count: usize) -> Vec<Vec<String>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut files: Vec<_> = fs::read_dir(self.root().join("log"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_none())
                .collect();
            if files.len() >= count || Instant::now() > deadline {
                files.sort();
                return files
                    .iter()
                    .map(|p| {
                        fs::read_to_string(p)
                            .unwrap()
                            .lines()
                            .map(String::from)
                            .collect()
                    })
                    .collect();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Asserts exactly `count` calls after a short grace period.
    fn assert_call_count(&self, count: usize) {
        std::thread::sleep(Duration::from_millis(300));
        let calls = self.calls(0);
        assert_eq!(calls.len(), count, "calls: {calls:?}");
    }

    /// Asserts no call arrives within a short grace period.
    fn assert_no_calls(&self) {
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            self.calls(0).is_empty(),
            "unexpected calls: {:?}",
            self.calls(0)
        );
    }
}

fn set(target: LaunchTarget) -> TabSet {
    TabSet {
        id: uuid::Uuid::now_v7(),
        name: "Operations".into(),
        color: None,
        tabs: URLS
            .iter()
            .enumerate()
            .map(|(i, u)| TabEntry {
                position: i as u32,
                ..TabEntry::new(Url::parse(u).unwrap())
            })
            .collect(),
        target,
        updated_at: Utc::now(),
        updated_by: DeviceId::new(),
        deleted: false,
    }
}

fn default_target() -> TabSet {
    set(LaunchTarget::default())
}

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn brave_default_opens_all_urls_in_one_new_window() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.desktop("brave-browser.desktop", "brave --ozone-platform=wayland %U");
    fx.set_default("brave-browser.desktop");

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Brave);
    assert_eq!(
        fx.calls(1),
        [args(&[
            "brave",
            "--ozone-platform=wayland",
            "--new-window",
            URLS[0],
            URLS[1],
            URLS[2]
        ])]
    );
}

fn brave_local_state(fx: &Fixture) {
    let dir = fx.root().join("config/BraveSoftware/Brave-Browser");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("Local State"),
        r#"{"profile":{"info_cache":{"Default":{"name":"Personal"},"Profile 1":{"name":"Work"}}}}"#,
    )
    .unwrap();
}

#[test]
fn brave_profile_display_name_maps_to_directory() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.set_default("brave-browser.desktop");
    brave_local_state(&fx);

    launch(
        &fx.env,
        &set(LaunchTarget {
            browser: None,
            profile: Some("Personal".into()),
        }),
    )
    .unwrap();

    assert_eq!(
        fx.calls(1)[0][..3],
        args(&["brave", "--profile-directory=Default", "--new-window"])
    );
}

#[test]
fn unknown_brave_profile_is_rejected_without_launching() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.set_default("brave-browser.desktop");
    brave_local_state(&fx);

    let err = launch(
        &fx.env,
        &set(LaunchTarget {
            browser: None,
            profile: Some("Nope".into()),
        }),
    )
    .unwrap_err();

    match err {
        Error::UnknownProfile { available, .. } => {
            assert!(available.contains(&"Personal".to_string()), "{available:?}");
            assert!(available.contains(&"Work".to_string()), "{available:?}");
        }
        other => panic!("expected UnknownProfile, got {other:?}"),
    }
    fx.assert_no_calls();
}

/// The URL a `--data` page from the Zen plan sends its tab on to.
fn redirect_target(data_url: &str) -> String {
    let encoded = data_url
        .strip_prefix("data:text/html;charset=utf-8,")
        .expect("an HTML data: URL");
    let mut bytes = Vec::new();
    let mut rest = encoded.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first == b'%' {
            let hex = std::str::from_utf8(&tail[..2]).unwrap();
            bytes.push(u8::from_str_radix(hex, 16).unwrap());
            rest = &tail[2..];
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    let html = String::from_utf8(bytes).unwrap();
    let start = html.find("location.replace(").expect("a redirect") + "location.replace(".len();
    let end = start + html[start..].find(')').unwrap();
    serde_json::from_str(&html[start..end]).unwrap()
}

/// Zen hands each `--new-tab` URL to Little Zen, a pop-up window, when
/// links from other apps are set to open there. `--data` skips that, so
/// each other tab opens as a page that replaces itself with its URL.
#[test]
fn zen_opens_last_url_in_new_window_then_prepends_the_rest() {
    let fx = Fixture::new();
    let zen = fx.fake_program(&fx.root().join("opt/zen-browser-bin/zen-bin"));
    fx.desktop("zen.desktop", &format!("{} %u", zen.display()));
    fx.set_default("zen.desktop");

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Zen);
    let calls = fx.calls(3);
    assert_eq!(calls[0], args(&["zen-bin", "--new-window", URLS[2]]));
    for (call, url) in calls[1..].iter().zip([URLS[1], URLS[0]]) {
        assert_eq!(call[..2], args(&["zen-bin", "--data"]));
        assert_eq!(redirect_target(&call[2]), url);
    }
}

/// Zen's window sync copies the tabs of open windows into a `--new-window`
/// window. `--blank-window` opens one that window sync leaves alone, but Zen
/// does not save a window opened that way when it is what starts Zen. So the
/// first tab uses it only when a Zen window is already open.
#[test]
fn zen_opens_the_set_in_an_unsynced_window_when_zen_is_already_open() {
    let mut fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    fx.hyprland(
        Duration::from_secs(3),
        &[
            (0, &["0xa:zen", "0xb"], "0xb"),
            (1, &["0xa:zen", "0xb", "0xc:zen"], "0xc"),
        ],
    );

    launch(&fx.env, &default_target()).unwrap();

    let calls = fx.calls(3);
    assert_eq!(calls[0], args(&["zen", "--blank-window", URLS[2]]));
    for (call, url) in calls[1..].iter().zip([URLS[1], URLS[0]]) {
        assert_eq!(call[..2], args(&["zen", "--data"]));
        assert_eq!(redirect_target(&call[2]), url);
    }
}

#[test]
fn zen_opens_the_set_in_a_new_window_when_no_zen_window_is_open() {
    let mut fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    fx.hyprland(
        Duration::from_secs(3),
        &[(0, &["0xb"], "0xb"), (1, &["0xb", "0xc:zen"], "0xc")],
    );

    launch(&fx.env, &default_target()).unwrap();

    assert_eq!(fx.calls(3)[0], args(&["zen", "--new-window", URLS[2]]));
}

#[test]
fn zen_profile_from_profiles_ini_is_passed_with_dash_p() {
    let fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    let dir = fx.root().join("config/zen");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("profiles.ini"),
        "[Profile0]\nName=Default Profile\nPath=abc.Default Profile\nDefault=1\n\n[General]\nVersion=2\n",
    )
    .unwrap();

    launch(
        &fx.env,
        &set(LaunchTarget {
            browser: None,
            profile: Some("Default Profile".into()),
        }),
    )
    .unwrap();

    assert_eq!(
        fx.calls(1)[0],
        args(&["zen", "-P", "Default Profile", "--new-window", URLS[2]])
    );
}

/// Writes a Zen `profiles.ini` with `profiles` (name, directory) and each
/// profile's `prefs.js`, in order, so the last one written is the newest.
fn zen_profiles(fx: &Fixture, profiles: &[(&str, &str, &str)]) {
    let root = fx.root().join("config/zen");
    let mut ini = String::new();
    for (i, (name, dir, prefs)) in profiles.iter().enumerate() {
        ini.push_str(&format!("[Profile{i}]\nName={name}\nPath={dir}\n\n"));
        fs::create_dir_all(root.join(dir)).unwrap();
        let prefs_js = root.join(dir).join("prefs.js");
        fs::write(&prefs_js, prefs).unwrap();
        let modified = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 + i as u64);
        fs::File::options()
            .write(true)
            .open(&prefs_js)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }
    fs::write(root.join("profiles.ini"), ini).unwrap();
}

const NEW_TABS_LAST: &str = "user_pref(\"zen.view.show-newtab-button-top\", false);\n";

/// Zen puts new tabs last when "new tab button on top" is off, so the rest
/// of the set goes in order after the first tab.
fn assert_zen_opens_in_order(fx: &Fixture, profile: &[&str]) {
    let calls = fx.calls(3);
    let mut first = args(&["zen"]);
    first.extend(args(profile));
    first.extend(args(&["--new-window", URLS[0]]));
    assert_eq!(calls[0], first);
    for (call, url) in calls[1..].iter().zip([URLS[1], URLS[2]]) {
        assert_eq!(call[call.len() - 2], "--data");
        assert_eq!(redirect_target(&call[call.len() - 1]), url);
    }
}

#[test]
fn zen_appends_the_rest_in_order_when_new_tabs_go_last() {
    let fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    zen_profiles(&fx, &[("Default", "abc.Default", NEW_TABS_LAST)]);

    launch(&fx.env, &default_target()).unwrap();

    assert_zen_opens_in_order(&fx, &[]);
}

/// Without a profile in the set, Zen opens the one in use: the profile whose
/// `prefs.js` Zen wrote last.
#[test]
fn zen_reads_the_tab_order_from_the_profile_used_last() {
    let fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    zen_profiles(
        &fx,
        &[("Old", "a.Old", ""), ("Daily", "b.Daily", NEW_TABS_LAST)],
    );

    launch(&fx.env, &default_target()).unwrap();

    assert_zen_opens_in_order(&fx, &[]);
}

#[test]
fn zen_reads_the_tab_order_from_the_sets_profile() {
    let fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    zen_profiles(
        &fx,
        &[("Work", "a.Work", NEW_TABS_LAST), ("Daily", "b.Daily", "")],
    );

    launch(
        &fx.env,
        &set(LaunchTarget {
            browser: None,
            profile: Some("Work".into()),
        }),
    )
    .unwrap();

    assert_zen_opens_in_order(&fx, &["-P", "Work"]);
}

/// Firefox's `--new-window` takes one URL: with more, the set splits over
/// two windows. New tabs are appended, so the rest go in order.
#[test]
fn firefox_opens_first_url_in_new_window_then_appends_the_rest() {
    let fx = Fixture::new();
    fx.fake_bin("firefox");
    fx.desktop("firefox.desktop", "firefox %u");
    fx.set_default("firefox.desktop");

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Firefox);
    assert_eq!(
        fx.calls(3),
        [
            args(&["firefox", "--new-window", URLS[0]]),
            args(&["firefox", "--new-tab", URLS[1]]),
            args(&["firefox", "--new-tab", URLS[2]]),
        ]
    );
}

#[test]
fn pinned_firefox_developer_edition_is_found_by_desktop_file() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.set_default("brave-browser.desktop");
    let firefox = fx.fake_program(&fx.root().join("usr/lib/firefox-developer-edition/firefox"));
    fx.desktop(
        "firefox-developer-edition.desktop",
        &format!("{} %u", firefox.display()),
    );

    let used = launch(
        &fx.env,
        &set(LaunchTarget {
            browser: Some(BrowserKind::Firefox),
            profile: None,
        }),
    )
    .unwrap();

    assert_eq!(used.kind, BrowserKind::Firefox);
    assert_eq!(
        used.desktop_id.as_deref(),
        Some("firefox-developer-edition.desktop")
    );
    assert_eq!(fx.calls(3)[0], args(&["firefox", "--new-window", URLS[0]]));
}

#[test]
fn pinned_firefox_developer_edition_is_found_on_path() {
    let fx = Fixture::new();
    fx.fake_bin("firefox-developer-edition");

    let used = launch(
        &fx.env,
        &set(LaunchTarget {
            browser: Some(BrowserKind::Firefox),
            profile: None,
        }),
    )
    .unwrap();

    assert_eq!(used.kind, BrowserKind::Firefox);
    assert_eq!(
        fx.calls(3)[0],
        args(&["firefox-developer-edition", "--new-window", URLS[0]])
    );
}

/// Freedesktop lookup: `<desktop>-mimeapps.list` beats `mimeapps.list` in
/// the same directory.
#[test]
fn desktop_specific_mimeapps_list_wins_over_the_generic_one() {
    let mut fx = Fixture::new();
    fx.fake_bin("brave");
    fx.fake_bin("zen");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("brave-browser.desktop");
    fs::write(
        fx.root().join("config/hyprland-mimeapps.list"),
        "[Default Applications]\nx-scheme-handler/https=zen.desktop\n",
    )
    .unwrap();
    fx.env.desktops = vec!["hyprland".into()];

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Zen);
}

#[test]
fn hyprland_waits_for_a_new_focused_window_before_adding_tabs() {
    let mut fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    fx.hyprland(
        Duration::from_secs(3),
        &[
            (0, &["0xa", "0xb"], "0xa"),
            (1, &["0xa", "0xb", "0xc"], "0xc"),
        ],
    );

    launch(&fx.env, &default_target()).unwrap();

    assert_eq!(fx.calls(3).len(), 3);
}

/// An existing window taking focus is not the new window: no tab is sent
/// to it, and the launch reports what it withheld.
#[test]
fn hyprland_focus_on_an_existing_window_withholds_the_rest() {
    let mut fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    fx.hyprland(
        Duration::from_millis(600),
        &[(0, &["0xa", "0xb"], "0xa"), (1, &["0xa", "0xb"], "0xb")],
    );

    let err = launch(&fx.env, &default_target()).unwrap_err();

    assert!(
        matches!(
            err,
            Error::IncompleteLaunch {
                opened: 1,
                total: 3
            }
        ),
        "{err:?}"
    );
    assert_eq!(fx.calls(1), [args(&["zen", "--new-window", URLS[2]])]);
    fx.assert_call_count(1);
}

/// A new window that is not focused cannot receive `--new-tab` calls.
#[test]
fn hyprland_new_window_without_focus_withholds_the_rest() {
    let mut fx = Fixture::new();
    fx.fake_bin("zen");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("zen.desktop");
    fx.hyprland(
        Duration::from_millis(600),
        &[(0, &["0xa"], "0xa"), (1, &["0xa", "0xc"], "0xa")],
    );

    let err = launch(&fx.env, &default_target()).unwrap_err();

    assert!(
        matches!(
            err,
            Error::IncompleteLaunch {
                opened: 1,
                total: 3
            }
        ),
        "{err:?}"
    );
    fx.assert_call_count(1);
}

/// Focus moving away mid-sequence stops the launch before the next tab.
#[test]
fn hyprland_focus_lost_mid_sequence_withholds_the_rest() {
    let mut fx = Fixture::new();
    fx.fake_bin("firefox");
    fx.desktop("firefox.desktop", "firefox %u");
    fx.set_default("firefox.desktop");
    fx.hyprland(
        Duration::from_secs(3),
        &[
            (0, &["0xa"], "0xa"),
            (1, &["0xa", "0xc"], "0xc"),
            (2, &["0xa", "0xc"], "0xa"),
        ],
    );

    let err = launch(&fx.env, &default_target()).unwrap_err();

    assert!(
        matches!(
            err,
            Error::IncompleteLaunch {
                opened: 2,
                total: 3
            }
        ),
        "{err:?}"
    );
    assert_eq!(
        fx.calls(2),
        [
            args(&["firefox", "--new-window", URLS[0]]),
            args(&["firefox", "--new-tab", URLS[1]]),
        ]
    );
    fx.assert_call_count(2);
}

/// Vivaldi as the default browser: installed, but not one Quiver supports.
fn vivaldi_default(fx: &Fixture) {
    fx.fake_bin("vivaldi");
    fx.fake_bin("xdg-open");
    fx.desktop("vivaldi-stable.desktop", "vivaldi %U");
    fx.set_default("vivaldi-stable.desktop");
}

fn vivaldi() -> BrowserKind {
    BrowserKind::Other("vivaldi-stable".into())
}

#[test]
fn unknown_default_browser_uses_xdg_open_per_url_when_the_setting_is_on() {
    let fx = Fixture::new();
    vivaldi_default(&fx);

    let launched = launch_with(&fx.env, &default_target(), XDG_OPEN).unwrap();

    assert_eq!(launched.browser.kind, vivaldi());
    assert_eq!(launched.instead_of, None);
    let calls: BTreeSet<_> = fx.calls(3).into_iter().collect();
    let expected: BTreeSet<_> = URLS.iter().map(|u| args(&["xdg-open", u])).collect();
    assert_eq!(calls, expected);
}

#[test]
fn unknown_default_browser_opens_in_the_first_installed_supported_browser() {
    let fx = Fixture::new();
    vivaldi_default(&fx);
    fx.fake_bin("brave");
    fx.fake_bin("firefox");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.desktop("firefox.desktop", "firefox %u");

    let launched = launch_with(&fx.env, &default_target(), LaunchSettings::default()).unwrap();

    assert_eq!(launched.browser.kind, BrowserKind::Firefox);
    assert_eq!(launched.instead_of, Some(vivaldi()));
    let calls = fx.calls(3);
    assert_eq!(calls[0], args(&["firefox", "--new-window", URLS[0]]));
    assert!(calls.iter().all(|c| c[0] == "firefox"), "{calls:?}");
}

#[test]
fn zen_comes_first_when_the_default_is_not_supported() {
    let fx = Fixture::new();
    vivaldi_default(&fx);
    fx.fake_bin("brave");
    fx.fake_bin("firefox");
    fx.fake_bin("zen");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.desktop("firefox.desktop", "firefox %u");
    fx.desktop("zen.desktop", "zen %u");

    let launched = launch_with(&fx.env, &default_target(), LaunchSettings::default()).unwrap();

    assert_eq!(launched.browser.kind, BrowserKind::Zen);
    assert_eq!(fx.calls(1)[0][0], "zen");
}

#[test]
fn a_set_pinned_to_an_unsupported_browser_opens_in_a_supported_one() {
    let fx = Fixture::new();
    vivaldi_default(&fx);
    fx.fake_bin("brave");
    fx.desktop("brave-browser.desktop", "brave %U");

    let launched = launch_with(
        &fx.env,
        &set(LaunchTarget {
            browser: Some(BrowserKind::Other("opera".into())),
            profile: Some("Work".into()),
        }),
        LaunchSettings::default(),
    )
    .unwrap();

    assert_eq!(launched.browser.kind, BrowserKind::Brave);
    assert_eq!(
        launched.instead_of,
        Some(BrowserKind::Other("opera".into()))
    );
    // The profile belonged to the other browser.
    assert_eq!(
        fx.calls(1),
        [args(&["brave", "--new-window", URLS[0], URLS[1], URLS[2]])]
    );
}

#[test]
fn no_supported_browser_installed_is_an_error() {
    let fx = Fixture::new();
    vivaldi_default(&fx);

    let err = launch_with(&fx.env, &default_target(), LaunchSettings::default()).unwrap_err();

    assert!(matches!(err, Error::NoSupportedBrowser), "{err:?}");
    assert!(err.to_string().contains("Zen, Firefox or Brave"), "{err}");
    fx.assert_no_calls();
}

#[test]
fn a_supported_default_is_used_as_is() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.fake_bin("zen");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("brave-browser.desktop");

    let launched = launch_with(&fx.env, &default_target(), LaunchSettings::default()).unwrap();

    assert_eq!(launched.browser.kind, BrowserKind::Brave);
    assert_eq!(launched.instead_of, None);
}

// --- installed browsers ---

fn kinds(browsers: &[DetectedBrowser]) -> Vec<BrowserKind> {
    browsers.iter().map(|b| b.kind.clone()).collect()
}

#[test]
fn installed_browsers_lists_the_supported_ones_zen_first() {
    let fx = Fixture::new();
    vivaldi_default(&fx);
    fx.fake_bin("brave");
    fx.fake_bin("zen");
    fx.desktop("brave-browser.desktop", "brave %U");

    let installed = quiver_launch::installed_browsers(&fx.env);

    // Zen is on PATH only; Vivaldi is installed but not supported.
    assert_eq!(kinds(&installed), [BrowserKind::Zen, BrowserKind::Brave]);
    assert_eq!(installed[0].command, args(&["zen"]));
}

#[test]
fn installed_browsers_finds_flatpaks_and_the_default_under_any_desktop_id() {
    let fx = Fixture::new();
    fx.fake_bin("flatpak");
    fx.desktop(
        "org.mozilla.firefox.desktop",
        "flatpak run --branch=stable org.mozilla.firefox @@u %u @@",
    );
    // An id Quiver does not know, but its Exec names a Zen binary.
    let zen = fx.fake_program(&fx.root().join("opt/zen/zen-bin"));
    fx.desktop("zen-twilight.desktop", &format!("{} %u", zen.display()));
    fx.set_default("zen-twilight.desktop");

    let installed = quiver_launch::installed_browsers(&fx.env);

    assert_eq!(kinds(&installed), [BrowserKind::Zen, BrowserKind::Firefox]);
    assert_eq!(
        installed[0].desktop_id.as_deref(),
        Some("zen-twilight.desktop")
    );
    assert_eq!(installed[1].command[..2], args(&["flatpak", "run"]));
}

#[test]
fn a_desktop_file_left_behind_by_an_uninstalled_browser_does_not_count() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.desktop("firefox.desktop", "firefox %u");
    fx.desktop("zen.desktop", "/opt/zen/zen-bin %u");

    let installed = quiver_launch::installed_browsers(&fx.env);

    assert_eq!(kinds(&installed), [BrowserKind::Brave]);
}

#[test]
fn installed_browsers_is_empty_without_a_supported_browser() {
    let fx = Fixture::new();
    vivaldi_default(&fx);

    assert!(quiver_launch::installed_browsers(&fx.env).is_empty());
}

#[test]
fn set_override_beats_the_system_default() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.fake_bin("zen");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.desktop("zen.desktop", "zen %u");
    fx.set_default("brave-browser.desktop");

    let used = launch(
        &fx.env,
        &set(LaunchTarget {
            browser: Some(BrowserKind::Zen),
            profile: None,
        }),
    )
    .unwrap();

    assert_eq!(used.kind, BrowserKind::Zen);
    assert_eq!(fx.calls(3)[0], args(&["zen", "--new-window", URLS[2]]));
}

#[test]
fn override_for_missing_browser_is_an_error() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.set_default("brave-browser.desktop");

    let err = launch(
        &fx.env,
        &set(LaunchTarget {
            browser: Some(BrowserKind::Firefox),
            profile: None,
        }),
    )
    .unwrap_err();

    assert!(
        matches!(err, Error::BrowserNotFound(BrowserKind::Firefox)),
        "{err:?}"
    );
    fx.assert_no_calls();
}

#[test]
fn default_is_re_detected_on_every_launch() {
    let fx = Fixture::new();
    fx.fake_bin("brave");
    fx.fake_bin("firefox");
    fx.desktop("brave-browser.desktop", "brave %U");
    fx.desktop("firefox.desktop", "firefox %u");

    fx.set_default("brave-browser.desktop");
    assert_eq!(
        launch(&fx.env, &default_target()).unwrap().kind,
        BrowserKind::Brave
    );
    fx.calls(1);

    fx.set_default("firefox.desktop");
    assert_eq!(
        launch(&fx.env, &default_target()).unwrap().kind,
        BrowserKind::Firefox
    );
    let calls = fx.calls(2);
    assert_eq!(calls[0][0], "brave");
    assert_eq!(calls[1][0], "firefox");
}

#[test]
fn flatpak_brave_keeps_the_flatpak_run_prefix() {
    let fx = Fixture::new();
    fx.fake_bin("flatpak");
    fx.desktop(
        "com.brave.Browser.desktop",
        "flatpak run --branch=stable --command=brave --file-forwarding com.brave.Browser @@u %U @@",
    );
    fx.set_default("com.brave.Browser.desktop");

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Brave);
    assert_eq!(
        fx.calls(1),
        [args(&[
            "flatpak",
            "run",
            "--branch=stable",
            "--command=brave",
            "--file-forwarding",
            "com.brave.Browser",
            "--new-window",
            URLS[0],
            URLS[1],
            URLS[2]
        ])]
    );
}

#[test]
fn empty_set_is_rejected() {
    let fx = Fixture::new();
    let mut empty = default_target();
    empty.tabs.clear();

    assert!(matches!(launch(&fx.env, &empty), Err(Error::EmptySet)));
}
