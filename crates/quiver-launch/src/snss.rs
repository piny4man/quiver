//! Reads Chromium's SNSS session files, as Brave writes them to
//! `<profile>/Sessions/Session_<timestamp>`.
//!
//! The file is a header (`SNSS`, then the version as a little-endian `i32`)
//! followed by commands: a `u16` size, a `u8` command id, then `size - 1`
//! bytes of payload. The browser replays the commands in order to rebuild
//! its windows; this module replays the few that decide which pages are
//! open, following `components/sessions/core/session_service_commands.cc`.
//! Other commands are skipped.

use std::collections::{BTreeMap, HashSet};

const SIGNATURE: &[u8] = b"SNSS";
const VERSION_WITH_MARKER: i32 = 3;
const VERSION_ENCRYPTED: i32 = 5;

const SET_TAB_WINDOW: u8 = 0;
const SET_TAB_INDEX_IN_WINDOW: u8 = 2;
const UPDATE_TAB_NAVIGATION: u8 = 6;
const SET_SELECTED_NAVIGATION_INDEX: u8 = 7;
const SET_SELECTED_TAB_IN_INDEX: u8 = 8;
const SET_WINDOW_TYPE: u8 = 9;
const TAB_CLOSED: u8 = 16;
const WINDOW_CLOSED: u8 = 17;
const SET_ACTIVE_WINDOW: u8 = 20;
const TAB_NAVIGATION_PATH_PRUNED: u8 = 24;

/// `SessionWindow::TYPE_NORMAL`; popups, app and devtools windows differ.
const NORMAL_WINDOW: i32 = 0;

/// A window as the session file describes it.
#[derive(Debug, Default)]
pub(crate) struct SessionWindow {
    pub focused: bool,
    /// Position of the selected tab in `tabs`.
    pub selected: usize,
    /// `(url, title)` of each tab's current page, in tab order.
    pub tabs: Vec<(String, String)>,
}

#[derive(Default)]
struct Tab {
    window: i32,
    visual_index: i32,
    current: i32,
    /// `(index, url, title)`, sorted by index.
    navigations: Vec<(i32, String, String)>,
}

#[derive(Default)]
struct Win {
    normal: bool,
    selected_tab: i32,
}

/// Replays the commands in `bytes`. Normal windows with at least one page
/// are returned, oldest first.
pub(crate) fn read(bytes: &[u8]) -> Result<Vec<SessionWindow>, String> {
    let rest = bytes
        .strip_prefix(SIGNATURE)
        .ok_or("not a session file (bad signature)")?;
    let (version, mut rest) = rest
        .split_at_checked(4)
        .ok_or("not a session file (bad signature)")?;
    match i32::from_le_bytes(version.try_into().expect("4 bytes")) {
        VERSION_WITH_MARKER => {}
        VERSION_ENCRYPTED => return Err("encrypted session files are not supported".into()),
        other => return Err(format!("unsupported session file version {other}")),
    }

    let mut tabs: BTreeMap<i32, Tab> = BTreeMap::new();
    let mut windows: BTreeMap<i32, Win> = BTreeMap::new();
    let mut closed_windows: HashSet<i32> = HashSet::new();
    let mut active = None;
    // A command cut short is the browser's write in progress: stop there and
    // keep what came before, as Chromium does.
    while let Some((size, after)) = rest.split_at_checked(2) {
        let size = u16::from_le_bytes(size.try_into().expect("2 bytes")) as usize;
        let Some((command, after)) = after.split_at_checked(size) else {
            break;
        };
        rest = after;
        let Some((&id, payload)) = command.split_first() else {
            continue;
        };
        let malformed = || format!("malformed command {id}");
        match id {
            SET_TAB_WINDOW => {
                let [window, tab] = fields(id, payload)?;
                tabs.entry(tab).or_default().window = window;
            }
            SET_TAB_INDEX_IN_WINDOW => {
                let [tab, index] = fields(id, payload)?;
                tabs.entry(tab).or_default().visual_index = index;
            }
            UPDATE_TAB_NAVIGATION => {
                let (tab, navigation) = navigation(payload).ok_or_else(malformed)?;
                let navigations = &mut tabs.entry(tab).or_default().navigations;
                match navigations.binary_search_by_key(&navigation.0, |n| n.0) {
                    Ok(i) => navigations[i] = navigation,
                    Err(i) => navigations.insert(i, navigation),
                }
            }
            SET_SELECTED_NAVIGATION_INDEX => {
                let [tab, index] = fields(id, payload)?;
                tabs.entry(tab).or_default().current = index;
            }
            SET_SELECTED_TAB_IN_INDEX => {
                let [window, index] = fields(id, payload)?;
                windows.entry(window).or_default().selected_tab = index;
            }
            SET_WINDOW_TYPE => {
                let [window, kind] = fields(id, payload)?;
                windows.entry(window).or_default().normal = kind == NORMAL_WINDOW;
            }
            TAB_CLOSED => {
                let [tab] = fields(id, payload)?;
                tabs.remove(&tab);
            }
            WINDOW_CLOSED => {
                let [window] = fields(id, payload)?;
                windows.remove(&window);
                closed_windows.insert(window);
            }
            SET_ACTIVE_WINDOW => {
                let [window] = fields(id, payload)?;
                active = Some(window);
            }
            TAB_NAVIGATION_PATH_PRUNED => {
                let [tab, index, count] = fields(id, payload)?;
                if index < 0 || count <= 0 {
                    return Err(malformed());
                }
                prune(tabs.entry(tab).or_default(), index, count);
            }
            _ => {}
        }
    }

    let mut by_window: BTreeMap<i32, Vec<Tab>> = BTreeMap::new();
    for (_, tab) in tabs {
        if tab.window != 0 && !tab.navigations.is_empty() {
            by_window.entry(tab.window).or_default().push(tab);
        }
    }
    // Window ids grow with each new window, so id order is age order.
    Ok(by_window
        .into_iter()
        .filter(|(id, _)| !closed_windows.contains(id))
        .filter_map(|(id, mut tabs)| {
            let window = windows.get(&id).filter(|w| w.normal)?;
            // Stable: ties keep tab id order, as in Chromium.
            tabs.sort_by_key(|tab| tab.visual_index);
            let selected = tabs
                .iter()
                .position(|tab| tab.visual_index == window.selected_tab)
                .unwrap_or(0);
            let tabs = tabs.into_iter().map(current_page).collect();
            Some(SessionWindow {
                focused: active == Some(id),
                selected,
                tabs,
            })
        })
        .collect())
}

/// The navigation the tab shows: the one at its current index, or the
/// closest after it, or its last one.
fn current_page(tab: Tab) -> (String, String) {
    let Tab {
        current,
        mut navigations,
        ..
    } = tab;
    let i = navigations
        .iter()
        .position(|n| n.0 >= current)
        .unwrap_or(navigations.len() - 1);
    let (_, url, title) = navigations.swap_remove(i);
    (url, title)
}

/// `count` navigations from `index` were removed: drop them, shift the rest
/// down, and move the current index the same way.
fn prune(tab: &mut Tab, index: i32, count: i32) {
    if tab.current >= index && tab.current < index + count {
        tab.current = index - 1;
    } else if tab.current >= index + count {
        tab.current -= count;
    }
    tab.navigations
        .retain(|n| n.0 < index || n.0 >= index + count);
    for navigation in &mut tab.navigations {
        if navigation.0 >= index {
            navigation.0 -= count;
        }
    }
}

/// The leading little-endian `i32`s of a fixed-size payload.
fn fields<const N: usize>(id: u8, payload: &[u8]) -> Result<[i32; N], String> {
    let bytes = payload
        .get(..N * 4)
        .ok_or_else(|| format!("malformed command {id}"))?;
    let mut out = [0; N];
    for (value, chunk) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *value = i32::from_le_bytes(*chunk);
    }
    Ok(out)
}

/// `UpdateTabNavigation`: a pickle of the tab id, then the navigation's
/// index, URL (UTF-8) and title (UTF-16). Later fields are not needed.
fn navigation(payload: &[u8]) -> Option<(i32, (i32, String, String))> {
    let mut pickle = Pickle::new(payload)?;
    let tab = pickle.int()?;
    let index = pickle.int()?;
    let url = String::from_utf8_lossy(pickle.bytes(1)?).into_owned();
    let title: Vec<u16> = pickle
        .bytes(2)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect();
    Some((tab, (index, url, String::from_utf16_lossy(&title))))
}

/// A `base::Pickle` reader: a `u32` payload size, then fields padded to
/// 4 bytes.
struct Pickle<'a> {
    rest: &'a [u8],
}

impl<'a> Pickle<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let size = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let start = data.len().checked_sub(size)?;
        (start >= 4 && start.is_multiple_of(4)).then(|| Self {
            rest: &data[start..],
        })
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let padded = len.checked_next_multiple_of(4)?;
        let field = self.rest.get(..len)?;
        self.rest = self.rest.get(padded..).unwrap_or_default();
        Some(field)
    }

    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    /// A length-prefixed string of `unit`-byte characters.
    fn bytes(&mut self, unit: usize) -> Option<&'a [u8]> {
        let len = usize::try_from(self.int()?).ok()?;
        self.take(len.checked_mul(unit)?)
    }
}
