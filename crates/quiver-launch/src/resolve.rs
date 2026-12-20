//! Which browser opens a set: the pinned one, else the system default.

use std::path::Path;

use quiver_core::{BrowserKind, LaunchTarget};

use crate::env::Environment;
use crate::{Error, Result, desktop};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedBrowser {
    pub kind: BrowserKind,
    /// The `.desktop` id it came from, if any.
    pub desktop_id: Option<String>,
    /// Program plus fixed arguments from `Exec`, without field codes. Empty
    /// for [`BrowserKind::Other`], which opens URLs through `xdg-open`.
    pub command: Vec<String>,
}

/// Picks the browser for `target`. Re-reads the system default every call.
pub fn resolve(env: &Environment, target: &LaunchTarget) -> Result<DetectedBrowser> {
    let default = system_default(env);
    let Some(wanted) = &target.browser else {
        return Ok(default.unwrap_or_else(|| other("unknown")));
    };
    if let Some(default) = default.filter(|d| &d.kind == wanted) {
        return Ok(default);
    }
    match wanted {
        BrowserKind::Other(name) => Ok(other(name)),
        kind => installed(env, kind).ok_or_else(|| Error::BrowserNotFound(kind.clone())),
    }
}

/// The browsers Quiver opens sets in, in the order one is picked when the
/// set's browser is not one of them.
pub const SUPPORTED_BROWSERS: [BrowserKind; 3] =
    [BrowserKind::Zen, BrowserKind::Firefox, BrowserKind::Brave];

/// The supported browsers installed on this machine, in
/// [`SUPPORTED_BROWSERS`] order. The system default counts under whatever
/// `.desktop` id it has; the others are found by their known ids, Flatpak
/// included, or their binary on `PATH`.
pub fn installed_browsers(env: &Environment) -> Vec<DetectedBrowser> {
    let default = system_default(env).filter(|d| runnable(env, d));
    SUPPORTED_BROWSERS
        .iter()
        .filter_map(|kind| match &default {
            Some(d) if &d.kind == kind => Some(d.clone()),
            _ => installed(env, kind),
        })
        .collect()
}

/// Whether the program a `.desktop` file runs is there. Uninstalling a
/// browser can leave its desktop file behind.
fn runnable(env: &Environment, browser: &DetectedBrowser) -> bool {
    browser
        .command
        .first()
        .is_some_and(|program| env.find_program(program).is_some())
}

/// The first `https` handler with a usable `Exec` line.
fn system_default(env: &Environment) -> Option<DetectedBrowser> {
    desktop::default_handlers(env)
        .into_iter()
        .find_map(|id| from_desktop(env, &id))
}

fn from_desktop(env: &Environment, id: &str) -> Option<DetectedBrowser> {
    let command = desktop::exec_command(&desktop::find_desktop_file(env, id)?)?;
    Some(match identify(&command) {
        Some(kind) => DetectedBrowser {
            kind,
            desktop_id: Some(id.to_owned()),
            command,
        },
        None => DetectedBrowser {
            desktop_id: Some(id.to_owned()),
            ..other(id.strip_suffix(".desktop").unwrap_or(id))
        },
    })
}

fn other(name: &str) -> DetectedBrowser {
    DetectedBrowser {
        kind: BrowserKind::Other(name.to_owned()),
        desktop_id: None,
        command: Vec::new(),
    }
}

/// A pinned browser that is not the default: its desktop file, else its
/// binary on `PATH`.
fn installed(env: &Environment, kind: &BrowserKind) -> Option<DetectedBrowser> {
    let (ids, binaries): (&[&str], &[&str]) = match kind {
        BrowserKind::Brave => (
            &[
                "brave-browser.desktop",
                "brave.desktop",
                "com.brave.Browser.desktop",
            ],
            &["brave", "brave-browser"],
        ),
        BrowserKind::Zen => (
            &[
                "zen.desktop",
                "zen-browser.desktop",
                "app.zen_browser.zen.desktop",
            ],
            &["zen-browser", "zen"],
        ),
        BrowserKind::Firefox => (
            &[
                "firefox.desktop",
                "firefox-developer-edition.desktop",
                "org.mozilla.firefox.desktop",
            ],
            &["firefox", "firefox-developer-edition"],
        ),
        BrowserKind::Other(_) => return None,
    };
    ids.iter()
        .filter_map(|id| from_desktop(env, id))
        .find(|b| &b.kind == kind && runnable(env, b))
        .or_else(|| {
            binaries
                .iter()
                .find(|bin| env.find_program(bin).is_some())
                .map(|bin| DetectedBrowser {
                    kind: kind.clone(),
                    desktop_id: None,
                    command: vec![(*bin).to_owned()],
                })
        })
}

/// Maps an `Exec` command to a known browser family by the basename of any
/// argument, so `flatpak run … com.brave.Browser` counts as Brave.
pub(crate) fn identify(command: &[String]) -> Option<BrowserKind> {
    command.iter().find_map(|arg| {
        let name = Path::new(arg).file_name()?.to_str()?;
        match name {
            "brave" | "brave-browser" | "brave-browser-stable" | "com.brave.Browser" => {
                Some(BrowserKind::Brave)
            }
            "zen" | "zen-bin" | "zen-browser" | "app.zen_browser.zen" => Some(BrowserKind::Zen),
            "firefox"
            | "firefox-bin"
            | "firefox-esr"
            | "firefox-developer-edition"
            | "org.mozilla.firefox" => Some(BrowserKind::Firefox),
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn identifies_browsers_by_basename() {
        assert_eq!(
            identify(&cmd(&["/usr/bin/brave-browser-stable"])),
            Some(BrowserKind::Brave)
        );
        assert_eq!(
            identify(&cmd(&["/opt/zen-browser-bin/zen-bin"])),
            Some(BrowserKind::Zen)
        );
        assert_eq!(
            identify(&cmd(&["flatpak", "run", "org.mozilla.firefox"])),
            Some(BrowserKind::Firefox)
        );
        assert_eq!(identify(&cmd(&["vivaldi"])), None);
    }
}
