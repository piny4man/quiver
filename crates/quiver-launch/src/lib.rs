//! Opens a tab set in a browser on Linux (NUKE-256).
//!
//! The flow is detect → plan → run:
//! - [`resolve`] finds the browser: the set's pinned one, else the system
//!   default from `mimeapps.list` / `xdg-settings`. It runs on every launch,
//!   so changing the default browser needs no Quiver config. When that
//!   browser is not one Quiver supports, [`launch`] picks the first of
//!   [`installed_browsers`] instead, unless the `xdg-open` fallback is on.
//! - [`plan`] turns the browser and URLs into command lines. Brave takes one
//!   call. Zen and Firefox need a sequence (see `docs/spikes/browser-cli.md`). Other
//!   browsers get `xdg-open` per URL.
//! - [`launch`] does both and spawns the commands detached.
//!
//! [`capture`] goes the other way: it reads the windows a browser has open
//! from its session file, so they can be saved as a set.

mod capture;
mod desktop;
mod env;
mod plan;
mod profile;
mod resolve;
mod run;
mod snss;

pub use capture::{CAPTURE_BROWSERS, Window, capture};
pub use env::{Environment, WindowWait};
pub use plan::{Plan, Step, ZenState, plan};
pub use resolve::{DetectedBrowser, SUPPORTED_BROWSERS, installed_browsers, resolve};

use std::path::PathBuf;

use quiver_core::{BrowserKind, LaunchSettings, TabSet};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the tab set has no tabs")]
    EmptySet,
    #[error("{0} is not installed (no .desktop file or binary found)")]
    BrowserNotFound(BrowserKind),
    #[error("no supported browser is installed: Quiver opens sets in Zen, Firefox or Brave")]
    NoSupportedBrowser,
    #[error("{browser} has no profile {requested:?} (available: {})", available.join(", "))]
    UnknownProfile {
        browser: BrowserKind,
        requested: String,
        available: Vec<String>,
    },
    #[error("program {0:?} not found on PATH")]
    ProgramNotFound(String),
    #[error(
        "opened {opened} of {total} tabs: the new browser window could not be confirmed, so the rest were not sent"
    )]
    IncompleteLaunch { opened: usize, total: usize },
    #[error("capturing tabs from {0} is not supported yet")]
    CaptureUnsupported(BrowserKind),
    #[error("{browser} has no saved session yet (it is written while the browser runs)")]
    NoSession { browser: BrowserKind },
    #[error("cannot read session file {}: {reason}", path.display())]
    BadSession { path: PathBuf, reason: String },
    #[error("failed to start {program:?}: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

/// What [`launch`] opened the set in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launched {
    pub browser: DetectedBrowser,
    /// The unsupported browser the set would have opened in, when
    /// [`Launched::browser`] was picked in its place.
    pub instead_of: Option<BrowserKind>,
}

/// Opens every tab of `set`, in order, in one new browser window.
///
/// A set whose browser Quiver does not support opens in the first of
/// [`installed_browsers`], without its pinned profile, which belonged to the
/// other browser. With `settings.xdg_open_fallback` on, it goes to
/// `xdg-open` instead.
///
/// Commands are spawned detached; this does not wait for the browser to exit.
pub fn launch(env: &Environment, set: &TabSet, settings: &LaunchSettings) -> Result<Launched> {
    if set.tabs.is_empty() {
        return Err(Error::EmptySet);
    }
    let mut browser = resolve(env, &set.target)?;
    let mut requested_profile = set.target.profile.as_deref();
    let mut instead_of = None;
    if let BrowserKind::Other(name) = &browser.kind
        && !settings.xdg_open_fallback
    {
        let supported = installed_browsers(env)
            .into_iter()
            .next()
            .ok_or(Error::NoSupportedBrowser)?;
        // `resolve` names a missing default browser "unknown".
        instead_of = (name != "unknown").then(|| browser.kind.clone());
        browser = supported;
        requested_profile = None;
    }
    let profile = match requested_profile {
        Some(requested) => profile::validate(env, &browser, requested)?,
        None => None,
    };
    let urls: Vec<_> = set.tabs.iter().map(|tab| tab.url.clone()).collect();
    let zen = if browser.kind == BrowserKind::Zen {
        ZenState {
            window_open: run::has_window(env, &browser.kind),
            new_tabs_first: profile::zen_new_tabs_first(env, &browser, profile.as_deref()),
        }
    } else {
        ZenState::default()
    };
    let plan = plan(&browser, profile.as_deref(), &urls, zen)?;
    run::execute(env, &plan)?;
    Ok(Launched {
        browser,
        instead_of,
    })
}
