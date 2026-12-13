//! Captures the tabs a browser has open by reading its session file, never
//! writing to it (NUKE-261).
//!
//! Firefox and Zen keep the running session in
//! `sessionstore-backups/recovery.jsonlz4` and write `sessionstore.jsonlz4`
//! on shutdown. Both are `mozlz4`: an 8-byte magic, the decompressed size as
//! a little-endian `u32`, then one LZ4 block of JSON.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use quiver_core::{BrowserKind, LaunchTarget, TabEntry};
use serde_json::Value;
use url::Url;

use crate::env::Environment;
use crate::profile::mozilla_profiles;
use crate::resolve::resolve;
use crate::{Error, Result};

const MAGIC: &[u8] = b"mozLz40\0";
/// Session files are a few MiB at most; refuse to allocate more than this
/// for a size header that may be corrupt.
const MAX_SESSION_BYTES: usize = 256 << 20;
const SESSION_FILES: [&str; 2] = [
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

/// Reads the open windows of `target`'s browser and profile.
///
/// Without a profile, reads the profile whose session was saved most
/// recently, which is the one in use. Windows with no web or file pages are
/// left out.
pub fn capture(env: &Environment, target: &LaunchTarget) -> Result<Vec<Window>> {
    let browser = resolve(env, target)?;
    if !matches!(browser.kind, BrowserKind::Firefox | BrowserKind::Zen) {
        return Err(Error::CaptureUnsupported(browser.kind));
    }
    let profiles = mozilla_profiles(env, &browser);
    let dirs: Vec<&Path> = match &target.profile {
        Some(requested) => {
            let profile = profiles
                .iter()
                .find(|p| &p.name == requested)
                .ok_or_else(|| Error::UnknownProfile {
                    browser: browser.kind.clone(),
                    requested: requested.clone(),
                    available: profiles.iter().map(|p| p.name.clone()).collect(),
                })?;
            vec![&profile.dir]
        }
        None => profiles.iter().map(|p| p.dir.as_path()).collect(),
    };
    let path = newest_session(&dirs).ok_or(Error::NoSession {
        browser: browser.kind,
    })?;
    let session = read_mozlz4(&path).map_err(|reason| Error::BadSession {
        path: path.clone(),
        reason,
    })?;
    Ok(windows(&session))
}

/// The most recently modified session file across `dirs`.
fn newest_session(dirs: &[&Path]) -> Option<PathBuf> {
    dirs.iter()
        .flat_map(|dir| SESSION_FILES.iter().map(|rel| dir.join(rel)))
        .filter_map(|path| {
            let modified: SystemTime = fs::metadata(&path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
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

fn windows(session: &Value) -> Vec<Window> {
    let focused = session["selectedWindow"].as_u64();
    session["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, window)| {
            let selected = window["selected"].as_u64().unwrap_or(1);
            let pages: Vec<(u64, TabEntry)> = window["tabs"]
                .as_array()
                .into_iter()
                .flatten()
                .zip(1u64..)
                .filter_map(|(tab, n)| Some((n, page(tab)?)))
                .collect();
            let title = pages
                .iter()
                .find(|(n, _)| *n == selected)
                .or(pages.first())
                .map(|(_, tab)| tab.title.clone().unwrap_or_else(|| tab.url.to_string()))?;
            let tabs = pages
                .into_iter()
                .zip(0u32..)
                .map(|((_, tab), position)| TabEntry { position, ..tab })
                .collect();
            Some(Window {
                title,
                focused: focused == Some(i as u64 + 1),
                tabs,
            })
        })
        .collect()
}

/// The page a tab shows: its current history entry, when that is a web or
/// file URL. Browser pages (`about:`, extensions) and Zen's hidden
/// placeholder tab are skipped.
fn page(tab: &Value) -> Option<TabEntry> {
    if tab["zenIsEmpty"].as_bool() == Some(true) {
        return None;
    }
    let entries = tab["entries"].as_array()?;
    let index = tab["index"].as_u64().map_or(entries.len(), |i| i as usize);
    let entry = entries.get(index.checked_sub(1)?)?;
    let url = Url::parse(entry["url"].as_str()?).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "file") {
        return None;
    }
    let title = entry["title"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    Some(TabEntry {
        url,
        title,
        position: 0,
    })
}
