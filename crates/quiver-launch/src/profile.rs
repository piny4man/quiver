//! Profile checks. Brave silently creates a missing `--profile-directory`,
//! and Firefox/Zen open the profile manager for an unknown `-P`, so a bad
//! name is rejected before launching.

use std::path::PathBuf;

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
    let flatpak = |app: &str| browser.command.iter().any(|arg| arg == app);
    let (found, available) = match &browser.kind {
        BrowserKind::Brave => {
            let dir = if flatpak("com.brave.Browser") {
                env.home.join(".var/app/com.brave.Browser/config")
            } else {
                env.config_home.clone()
            };
            brave(
                dir.join("BraveSoftware/Brave-Browser/Local State"),
                requested,
            )
        }
        BrowserKind::Zen => {
            let roots = if flatpak("app.zen_browser.zen") {
                vec![env.home.join(".var/app/app.zen_browser.zen/.zen")]
            } else {
                vec![env.config_home.join("zen"), env.home.join(".zen")]
            };
            mozilla(roots, requested)
        }
        BrowserKind::Firefox => {
            let roots = if flatpak("org.mozilla.firefox") {
                vec![
                    env.home
                        .join(".var/app/org.mozilla.firefox/.mozilla/firefox"),
                ]
            } else {
                vec![
                    env.config_home.join("mozilla/firefox"),
                    env.home.join(".mozilla/firefox"),
                ]
            };
            mozilla(roots, requested)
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

/// Brave profiles from `Local State` → `profile.info_cache`, as
/// `(directory, display name)`. Returns the directory for either form.
fn brave(local_state: PathBuf, requested: &str) -> (Option<String>, Vec<String>) {
    let profiles: Vec<(String, String)> = std::fs::read_to_string(local_state)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| json["profile"]["info_cache"].as_object().cloned())
        .map(|cache| {
            cache
                .iter()
                .map(|(dir, info)| {
                    let name = info["name"].as_str().unwrap_or(dir).to_owned();
                    (dir.clone(), name)
                })
                .collect()
        })
        .unwrap_or_default();
    let found = profiles
        .iter()
        .find(|(dir, name)| dir == requested || name == requested)
        .map(|(dir, _)| dir.clone());
    let available = profiles
        .into_iter()
        .map(|(dir, name)| if dir == name { dir } else { name })
        .collect();
    (found, available)
}

/// Firefox/Zen profile names from the first `profiles.ini` found.
fn mozilla(roots: Vec<PathBuf>, requested: &str) -> (Option<String>, Vec<String>) {
    let names: Vec<String> = roots
        .iter()
        .find_map(|root| std::fs::read_to_string(root.join("profiles.ini")).ok())
        .map(|text| {
            let mut in_profile = false;
            let mut names = Vec::new();
            for line in text.lines().map(str::trim) {
                if line.starts_with('[') {
                    in_profile = line.starts_with("[Profile");
                } else if in_profile && let Some(name) = line.strip_prefix("Name=") {
                    names.push(name.to_owned());
                }
            }
            names
        })
        .unwrap_or_default();
    let found = names.iter().find(|n| *n == requested).cloned();
    (found, names)
}
