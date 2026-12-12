//! End-to-end launches against fake browsers. Each fake is a shell script that
//! records its arguments, one file per call, so no real browser is started.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use chrono::Utc;
use quiver_core::{BrowserKind, DeviceId, LaunchTarget, TabEntry, TabSet};
use quiver_launch::{DetectedBrowser, Environment, Error, WindowWait};
use tempfile::TempDir;
use url::Url;

/// Tests run on parallel threads. A fork in one test can inherit another
/// test's half-written fake program, and exec of that file then fails with
/// ETXTBSY. Writers take this lock exclusively; launches share it.
static EXEC_LOCK: RwLock<()> = RwLock::new(());

fn launch(env: &Environment, set: &TabSet) -> Result<DetectedBrowser, Error> {
    let _shared = EXEC_LOCK.read().unwrap_or_else(|e| e.into_inner());
    quiver_launch::launch(env, set)
}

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
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _exclusive = EXEC_LOCK.write().unwrap_or_else(|e| e.into_inner());
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        path.to_path_buf()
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

#[test]
fn zen_opens_last_url_in_new_window_then_prepends_the_rest() {
    let fx = Fixture::new();
    let zen = fx.fake_program(&fx.root().join("opt/zen-browser-bin/zen-bin"));
    fx.desktop("zen.desktop", &format!("{} %u", zen.display()));
    fx.set_default("zen.desktop");

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Zen);
    assert_eq!(
        fx.calls(3),
        [
            args(&["zen-bin", "--new-window", URLS[2]]),
            args(&["zen-bin", "--new-tab", URLS[1]]),
            args(&["zen-bin", "--new-tab", URLS[0]]),
        ]
    );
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

#[test]
fn firefox_opens_all_urls_in_one_new_window() {
    let fx = Fixture::new();
    fx.fake_bin("firefox");
    fx.desktop("firefox.desktop", "firefox %u");
    fx.set_default("firefox.desktop");

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Firefox);
    assert_eq!(
        fx.calls(1),
        [args(&[
            "firefox",
            "--new-window",
            URLS[0],
            URLS[1],
            URLS[2]
        ])]
    );
}

#[test]
fn unknown_default_browser_falls_back_to_xdg_open_per_url() {
    let fx = Fixture::new();
    fx.fake_bin("vivaldi");
    fx.fake_bin("xdg-open");
    fx.desktop("vivaldi-stable.desktop", "vivaldi %U");
    fx.set_default("vivaldi-stable.desktop");

    let used = launch(&fx.env, &default_target()).unwrap();

    assert_eq!(used.kind, BrowserKind::Other("vivaldi-stable".into()));
    let calls: BTreeSet<_> = fx.calls(3).into_iter().collect();
    let expected: BTreeSet<_> = URLS.iter().map(|u| args(&["xdg-open", u])).collect();
    assert_eq!(calls, expected);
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
