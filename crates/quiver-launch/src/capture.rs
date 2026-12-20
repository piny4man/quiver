//! Captures the tabs a browser has open by reading its session file, never
//! writing to it (NUKE-261).
//!
//! Firefox and Zen keep the running session in
//! `sessionstore-backups/recovery.jsonlz4` and write `sessionstore.jsonlz4`
//! on shutdown. Both are `mozlz4`: an 8-byte magic, the decompressed size as
//! a little-endian `u32`, then one LZ4 block of JSON.
//!
//! Brave keeps it in `<profile>/Sessions/Session_<timestamp>`, in
//! Chromium's SNSS format (see [`crate::snss`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use quiver_core::{BrowserKind, LaunchTarget, TabEntry};
use serde_json::Value;
use url::Url;

use crate::env::Environment;
use crate::profile::{brave_profiles, brave_root, mozilla_profiles};
use crate::resolve::resolve;
use crate::snss;
use crate::{Error, Result};

const MAGIC: &[u8] = b"mozLz40\0";
/// Session files are a few MiB at most; refuse to allocate more than this
/// for a size header that may be corrupt.
const MAX_SESSION_BYTES: usize = 256 << 20;
const MOZILLA_SESSION_FILES: [&str; 2] = [
    "sessionstore-backups/recovery.jsonlz4",
    "sessionstore.jsonlz4",
];

/// One browser window from the session file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// Title of the window's selected tab, or its URL when it has no title.
    pub title: String,
    /// The window that had focus last.
    pub focused: bool,
    /// Web and file pages, in tab order.
    pub tabs: Vec<TabEntry>,
}

/// The browsers [`capture`] can read, by name.
pub const CAPTURE_BROWSERS: [&str; 3] = ["Firefox", "Zen", "Brave"];

/// Reads the open windows of `target`'s browser and profile.
///
/// Without a profile, reads the profile whose session was saved most
/// recently, which is the one in use. Windows with no web or file pages are
/// left out.
pub fn capture(env: &Environment, target: &LaunchTarget) -> Result<Vec<Window>> {
    let browser = resolve(env, target)?;
    let kind = browser.kind.clone();
    let profiles: Vec<Profile> = match &kind {
        BrowserKind::Firefox | BrowserKind::Zen => mozilla_profiles(env, &browser)
            .into_iter()
            .map(|p| Profile {
                files: MOZILLA_SESSION_FILES
                    .iter()
                    .map(|f| p.dir.join(f))
                    .collect(),
                name: p.name,
                alias: None,
            })
            .collect(),
        BrowserKind::Brave => {
            let root = brave_root(env, &browser);
            brave_profiles(env, &browser)
                .into_iter()
                .map(|p| Profile {
                    files: brave_session_files(&root.join(&p.dir)),
                    name: p.name,
                    alias: Some(p.dir),
                })
                .collect()
        }
        BrowserKind::Other(_) => return Err(Error::CaptureUnsupported(kind)),
    };
    let candidates: Vec<&PathBuf> = match &target.profile {
        Some(requested) => profiles
            .iter()
            .find(|p| &p.name == requested || p.alias.as_ref() == Some(requested))
            .ok_or_else(|| Error::UnknownProfile {
                browser: kind.clone(),
                requested: requested.clone(),
                available: profiles.iter().map(|p| p.name.clone()).collect(),
            })?
            .files
            .iter()
            .collect(),
        None => profiles.iter().flat_map(|p| &p.files).collect(),
    };
    let path = newest(&candidates).ok_or(Error::NoSession {
        browser: kind.clone(),
    })?;
    let bad = |reason| Error::BadSession {
        path: path.clone(),
        reason,
    };
    if kind == BrowserKind::Brave {
        let bytes = fs::read(&path).map_err(|e| bad(e.to_string()))?;
        let windows = snss::read(&bytes).map_err(bad)?;
        Ok(windows
            .into_iter()
            .filter_map(|w| {
                let tabs = w.tabs.iter().map(|(url, title)| web_page(url, title));
                window(w.focused, w.selected, tabs)
            })
            .collect())
    } else {
        let session = read_mozlz4(&path).map_err(bad)?;
        Ok(mozilla_windows(&session))
    }
}

/// A profile and the session files it may have.
struct Profile {
    name: String,
    /// Another name it answers to: the directory, for Brave.
    alias: Option<String>,
    files: Vec<PathBuf>,
}

/// `Session_*` files in a Brave profile's `Sessions` directory. `Tabs_*`
/// files hold recently closed tabs and `Apps_*` app windows.
fn brave_session_files(profile: &Path) -> Vec<PathBuf> {
    fs::read_dir(profile.join("Sessions"))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("Session_"))
        .map(|entry| entry.path())
        .collect()
}

/// The most recently modified of `paths` that exists.
fn newest(paths: &[&PathBuf]) -> Option<PathBuf> {
    paths
        .iter()
        .filter_map(|path| {
            let modified: SystemTime = fs::metadata(path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path.to_path_buf())
}

fn read_mozlz4(path: &Path) -> std::result::Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let rest = bytes
        .strip_prefix(MAGIC)
        .ok_or("not a mozlz4 file (bad magic)")?;
    let (size, block) = rest.split_at_checked(4).ok_or("truncated header")?;
    let size = u32::from_le_bytes(size.try_into().expect("4 bytes")) as usize;
    if size > MAX_SESSION_BYTES {
        return Err(format!("declared size {size} bytes is too large"));
    }
    let json = lz4_flex::block::decompress(block, size).map_err(|e| e.to_string())?;
    serde_json::from_slice(&json).map_err(|e| e.to_string())
}

fn mozilla_windows(session: &Value) -> Vec<Window> {
    let focused = session["selectedWindow"].as_u64();
    session["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, w)| {
            let selected = w["selected"].as_u64().unwrap_or(1).saturating_sub(1);
            let tabs = w["tabs"].as_array().into_iter().flatten().map(mozilla_page);
            window(focused == Some(i as u64 + 1), selected as usize, tabs)
        })
        .collect()
}

/// A window from its tabs in order, `None` for tabs that are left out.
/// Its title comes from the tab at `selected`, or the first one kept. `None`
/// when no tab is kept.
fn window(
    focused: bool,
    selected: usize,
    tabs: impl Iterator<Item = Option<TabEntry>>,
) -> Option<Window> {
    let pages: Vec<(usize, TabEntry)> = tabs
        .enumerate()
        .filter_map(|(i, tab)| Some((i, tab?)))
        .collect();
    let title = pages
        .iter()
        .find(|(i, _)| *i == selected)
        .or(pages.first())
        .map(|(_, tab)| tab.title.clone().unwrap_or_else(|| tab.url.to_string()))?;
    let tabs = pages
        .into_iter()
        .zip(0u32..)
        .map(|((_, tab), position)| TabEntry { position, ..tab })
        .collect();
    Some(Window {
        title,
        focused,
        tabs,
    })
}

/// The page a Firefox or Zen tab shows: its current history entry. Zen's
/// hidden placeholder tab is skipped.
fn mozilla_page(tab: &Value) -> Option<TabEntry> {
    if tab["zenIsEmpty"].as_bool() == Some(true) {
        return None;
    }
    let entries = tab["entries"].as_array()?;
    let index = tab["index"].as_u64().map_or(entries.len(), |i| i as usize);
    let entry = entries.get(index.checked_sub(1)?)?;
    web_page(
        entry["url"].as_str()?,
        entry["title"].as_str().unwrap_or(""),
    )
}

/// A web or file page. Browser pages (`about:`, `brave://`, extensions) are
/// `None`.
fn web_page(url: &str, title: &str) -> Option<TabEntry> {
    let url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "file") {
        return None;
    }
    Some(TabEntry {
        url,
        title: (!title.is_empty()).then(|| title.to_owned()),
        position: 0,
    })
}
