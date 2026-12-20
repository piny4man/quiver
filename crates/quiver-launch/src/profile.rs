//! Profile checks. Brave silently creates a missing `--profile-directory`,
//! and Firefox/Zen open the profile manager for an unknown `-P`, so a bad
//! name is rejected before launching.

use std::path::{Path, PathBuf};

use quiver_core::BrowserKind;

use crate::env::Environment;
use crate::resolve::DetectedBrowser;
use crate::{Error, Result};

/// Maps a requested profile to the value the browser expects: the profile
/// directory for Brave (display names are accepted too), the profile name
/// for Firefox/Zen. `None` for browsers without profile support.
pub(crate) fn validate(
    env: &Environment,
    browser: &DetectedBrowser,
    requested: &str,
) -> Result<Option<String>> {
    let (found, available) = match &browser.kind {
        BrowserKind::Brave => {
            let profiles = brave_profiles(env, browser);
            let found = profiles
                .iter()
                .find(|p| p.dir == requested || p.name == requested)
                .map(|p| p.dir.clone());
            (found, profiles.into_iter().map(|p| p.label()).collect())
        }
        BrowserKind::Zen | BrowserKind::Firefox => {
            let names: Vec<String> = mozilla_profiles(env, browser)
                .into_iter()
                .map(|profile| profile.name)
                .collect();
            (names.iter().find(|n| *n == requested).cloned(), names)
        }
        BrowserKind::Other(_) => return Ok(None),
    };
    match found {
        Some(value) => Ok(Some(value)),
        None => Err(Error::UnknownProfile {
            browser: browser.kind.clone(),
            requested: requested.to_owned(),
            available,
        }),
    }
}

/// A Brave profile from `Local State`.
#[derive(Debug, Clone)]
pub(crate) struct BraveProfile {
    /// The directory name, which `--profile-directory` takes.
    pub dir: String,
    /// The name shown in Brave's profile menu.
    pub name: String,
}

impl BraveProfile {
    /// The display name, unless it is just the directory name again.
    fn label(self) -> String {
        if self.dir == self.name {
            self.dir
        } else {
            self.name
        }
    }
}

/// Brave's user data directory, which holds `Local State` and one directory
/// per profile.
pub(crate) fn brave_root(env: &Environment, browser: &DetectedBrowser) -> PathBuf {
    let config = if is_flatpak(browser, "com.brave.Browser") {
        env.home.join(".var/app/com.brave.Browser/config")
    } else {
        env.config_home.clone()
    };
    config.join("BraveSoftware/Brave-Browser")
}

/// Profiles from `Local State` → `profile.info_cache`, sorted by directory.
pub(crate) fn brave_profiles(env: &Environment, browser: &DetectedBrowser) -> Vec<BraveProfile> {
    std::fs::read_to_string(brave_root(env, browser).join("Local State"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| json["profile"]["info_cache"].as_object().cloned())
        .map(|cache| {
            cache
                .iter()
                .map(|(dir, info)| BraveProfile {
                    dir: dir.clone(),
                    name: info["name"].as_str().unwrap_or(dir).to_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn is_flatpak(browser: &DetectedBrowser, app: &str) -> bool {
    browser.command.iter().any(|arg| arg == app)
}

/// A Firefox/Zen profile from `profiles.ini`.
#[derive(Debug, Clone)]
pub(crate) struct MozillaProfile {
    pub name: String,
    pub dir: PathBuf,
}

/// Profiles from the first `profiles.ini` found for a Firefox or Zen
/// browser. Empty for other browsers.
pub(crate) fn mozilla_profiles(
    env: &Environment,
    browser: &DetectedBrowser,
) -> Vec<MozillaProfile> {
    let roots = match &browser.kind {
        BrowserKind::Zen if is_flatpak(browser, "app.zen_browser.zen") => {
            vec![env.home.join(".var/app/app.zen_browser.zen/.zen")]
        }
        BrowserKind::Zen => vec![env.config_home.join("zen"), env.home.join(".zen")],
        BrowserKind::Firefox if is_flatpak(browser, "org.mozilla.firefox") => {
            vec![
                env.home
                    .join(".var/app/org.mozilla.firefox/.mozilla/firefox"),
            ]
        }
        BrowserKind::Firefox => vec![
            env.config_home.join("mozilla/firefox"),
            env.home.join(".mozilla/firefox"),
        ],
        _ => return Vec::new(),
    };
    roots
        .iter()
        .find_map(|root| {
            let text = std::fs::read_to_string(root.join("profiles.ini")).ok()?;
            Some(parse_profiles_ini(root, &text))
        })
        .unwrap_or_default()
}

/// `[ProfileN]` sections with their `Name`, `Path` and `IsRelative` keys.
fn parse_profiles_ini(root: &Path, text: &str) -> Vec<MozillaProfile> {
    #[derive(Default)]
    struct Section {
        name: Option<String>,
        path: Option<String>,
        relative: bool,
    }
    let mut sections: Vec<Section> = Vec::new();
    let mut in_profile = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_profile = line.starts_with("[Profile");
            if in_profile {
                sections.push(Section {
                    relative: true,
                    ..Default::default()
                });
            }
        } else if in_profile && let Some(section) = sections.last_mut() {
            if let Some(name) = line.strip_prefix("Name=") {
                section.name = Some(name.to_owned());
            } else if let Some(path) = line.strip_prefix("Path=") {
                section.path = Some(path.to_owned());
            } else if let Some(relative) = line.strip_prefix("IsRelative=") {
                section.relative = relative != "0";
            }
        }
    }
    sections
        .into_iter()
        .filter_map(|section| {
            let path = section.path?;
            let dir = if section.relative {
                root.join(path)
            } else {
                PathBuf::from(path)
            };
            Some(MozillaProfile {
                name: section.name?,
                dir,
            })
        })
        .collect()
}

/// Whether Zen puts new tabs first in `profile`, or else in the profile Zen
/// uses: the one whose `prefs.js` it wrote last. Zen's default is first.
pub(crate) fn zen_new_tabs_first(
    env: &Environment,
    browser: &DetectedBrowser,
    profile: Option<&str>,
) -> bool {
    let prefs = mozilla_profiles(env, browser)
        .into_iter()
        .filter(|p| profile.is_none_or(|name| p.name == name))
        .filter_map(|p| {
            let path = p.dir.join("prefs.js");
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .max_by_key(|(modified, _)| *modified)
        .and_then(|(_, path)| std::fs::read_to_string(path).ok());
    prefs.is_none_or(|text| {
        !text.lines().any(|line| {
            let line: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            line == r#"user_pref("zen.view.show-newtab-button-top",false);"#
        })
    })
}
