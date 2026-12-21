//! The merge state of one set (NUKE-292).
//!
//! Every set carries a version counter per device: its [`Clock`]. Each local
//! write takes the next counter of this device, a [`Dot`], and stamps the
//! values it changes with it. Two copies then merge without a base and
//! without clock times: a value is dropped only when the other copy has seen
//! the write that made it ([`Clock::covers`]) and replaced it. Writes that
//! did not see each other both stay; if they disagree, that is a conflict.
//!
//! Name, color, browser, profile, "deleted or not" and each tab's title are
//! such values. Every edit also writes "not deleted", so a delete and an edit
//! that did not see each other conflict. Tabs are keyed by URL (and which
//! copy of that URL, for duplicates): a tab is gone only when the other side
//! saw it and removed it. Order is a value too, but disagreeing orders are
//! never a conflict: the newest is kept and the other side's tabs are placed
//! after the tab they followed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::model::{BrowserKind, DeviceId, LaunchTarget, Member, TabEntry, TabSet};
use crate::store::Error;

/// One write: the `counter`-th change this device made to the set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Dot {
    pub counter: u64,
    pub device: DeviceId,
}

/// The writes a copy has seen: for each device, its highest counter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Clock(BTreeMap<DeviceId, u64>);

impl Clock {
    pub fn covers(&self, dot: &Dot) -> bool {
        self.0
            .get(&dot.device)
            .is_some_and(|seen| *seen >= dot.counter)
    }

    /// Whether every write `self` has seen, `other` has seen too.
    pub fn le(&self, other: &Clock) -> bool {
        self.0
            .iter()
            .all(|(device, seen)| other.0.get(device).is_some_and(|o| o >= seen))
    }

    fn next(&mut self, device: DeviceId) -> Dot {
        let counter = self.0.entry(device).or_default();
        *counter += 1;
        Dot {
            counter: *counter,
            device,
        }
    }

    /// Every write either clock has seen.
    pub fn join(&self, other: &Clock) -> Clock {
        let mut out = self.0.clone();
        for (device, seen) in &other.0 {
            let entry = out.entry(*device).or_default();
            *entry = (*entry).max(*seen);
        }
        Clock(out)
    }
}

/// What one member already has from this device through the change queue
/// or a direct sync: each set's clock, and each member record's version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivered {
    pub clocks: BTreeMap<Uuid, Clock>,
    /// Endpoint id to `(version, removed)` of the member records it has.
    pub members: BTreeMap<String, (u64, bool)>,
}

impl Delivered {
    /// Whether the member has every write in `clock` for set `id`.
    pub fn covers(&self, id: Uuid, clock: &Clock) -> bool {
        self.clocks.get(&id).is_some_and(|seen| clock.le(seen))
    }

    /// Records that the member now has `clocks`, keeping what it had.
    pub fn note<'a>(&mut self, clocks: impl IntoIterator<Item = &'a (Uuid, Clock)>) {
        for (id, clock) in clocks {
            let seen = self.clocks.entry(*id).or_default();
            *seen = seen.join(clock);
        }
    }

    /// Whether the member has `member`'s record, or one that wins over it.
    pub fn has_member(&self, member: &Member) -> bool {
        self.members
            .get(&member.endpoint_id)
            .is_some_and(|stamp| !wins(member, *stamp))
    }

    /// Records that the member now has these member records, keeping newer
    /// ones it had.
    pub fn note_members<'a>(&mut self, members: impl IntoIterator<Item = &'a Member>) {
        for member in members {
            if !self.has_member(member) {
                self.members
                    .insert(member.endpoint_id.clone(), (member.version, member.removed));
            }
        }
    }
}

/// Whether `member` wins over the record stamped `(version, removed)`, the
/// same rule [`crate::Store::merge_members`] keeps.
fn wins(member: &Member, (version, removed): (u64, bool)) -> bool {
    member.version > version || (member.version == version && member.removed && !removed)
}

/// What a conflict is about, with this device's value and the other one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conflict {
    Name {
        mine: String,
        theirs: String,
    },
    Color {
        mine: Option<String>,
        theirs: Option<String>,
    },
    Browser {
        mine: Option<BrowserKind>,
        theirs: Option<BrowserKind>,
    },
    Profile {
        mine: Option<String>,
        theirs: Option<String>,
    },
    TabTitle {
        url: Url,
        mine: Option<String>,
        theirs: Option<String>,
    },
    /// Deleted on one device and edited on another. `here` is whether this
    /// device has it deleted.
    Deleted {
        here: bool,
    },
}

/// One line for people: what changed, here and on the other device.
impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn quoted(value: Option<&str>) -> String {
            value.map_or_else(|| "none".to_owned(), |v| format!("{v:?}"))
        }
        fn browser(value: Option<&BrowserKind>) -> String {
            value.map_or_else(|| "default".to_owned(), ToString::to_string)
        }
        let (what, mine, theirs) = match self {
            Self::Deleted { here: true } => {
                return f.write_str("deleted here, edited on another device");
            }
            Self::Deleted { here: false } => {
                return f.write_str("edited here, deleted on another device");
            }
            Self::Name { mine, theirs } => (
                "name".to_owned(),
                format!("{mine:?}"),
                format!("{theirs:?}"),
            ),
            Self::Color { mine, theirs } => (
                "color".to_owned(),
                quoted(mine.as_deref()),
                quoted(theirs.as_deref()),
            ),
            Self::Browser { mine, theirs } => (
                "browser".to_owned(),
                browser(mine.as_ref()),
                browser(theirs.as_ref()),
            ),
            Self::Profile { mine, theirs } => (
                "profile".to_owned(),
                quoted(mine.as_deref()),
                quoted(theirs.as_deref()),
            ),
            Self::TabTitle { url, mine, theirs } => (
                format!("title of {url}"),
                quoted(mine.as_deref()),
                quoted(theirs.as_deref()),
            ),
        };
        write!(f, "{what}: {mine} here, {theirs} on another device")
    }
}

/// How to settle the conflicts of a set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    Mine,
    Theirs,
    /// Keep mine, and save theirs as a new set.
    Both,
}

/// A value and the writes that made it. More than one sibling means writes
/// that did not see each other. Siblings are sorted by dot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct Register<T>(Vec<(T, Dot)>);

impl<T: Clone + PartialEq> Register<T> {
    fn new(value: T, dot: Dot) -> Self {
        Self(vec![(value, dot)])
    }

    fn set(&mut self, value: T, dot: Dot) {
        self.0 = vec![(value, dot)];
    }

    /// Writes `next` if it differs from what this device showed, or if it
    /// settles siblings that agree anyway.
    fn write(&mut self, shown: &T, next: T, dot: Dot) {
        if next != *shown || (self.0.len() > 1 && !self.is_conflict()) {
            self.set(next, dot);
        }
    }

    fn has(&self, dot: &Dot) -> bool {
        self.0.iter().any(|(_, d)| d == dot)
    }

    /// Keeps every sibling the other side also has or has not seen yet.
    fn merge(&self, ours: &Clock, other: &Self, theirs: &Clock) -> Self {
        let mut out: Vec<(T, Dot)> = self
            .0
            .iter()
            .filter(|(_, dot)| other.has(dot) || !theirs.covers(dot))
            .cloned()
            .collect();
        out.extend(
            other
                .0
                .iter()
                .filter(|(_, dot)| !self.has(dot) && !ours.covers(dot))
                .cloned(),
        );
        out.sort_by_key(|(_, dot)| *dot);
        Self(out)
    }

    fn newest(&self) -> &T {
        &self.0.last().expect("a register is never empty").0
    }

    fn is_conflict(&self) -> bool {
        let first = self.newest();
        self.0.iter().any(|(value, _)| value != first)
    }

    /// The value to show: `mine` while it is still a sibling, else the newest.
    fn pick(&self, mine: Option<&T>) -> &T {
        mine.and_then(|mine| self.0.iter().find(|(value, _)| value == mine))
            .map_or_else(|| self.newest(), |(value, _)| value)
    }

    /// The newest sibling that is not `mine`.
    fn theirs(&self, mine: &T) -> &T {
        self.0
            .iter()
            .rev()
            .find(|(value, _)| value != mine)
            .map_or_else(|| self.newest(), |(value, _)| value)
    }

    /// The value to keep when settling a conflict.
    fn chosen(&self, mine: &T, theirs: bool) -> T {
        if theirs && self.is_conflict() {
            self.theirs(mine).clone()
        } else {
            self.pick(Some(mine)).clone()
        }
    }

    fn settle(&mut self, mine: &T, keep: Keep, dot: Dot) {
        if self.is_conflict() {
            let value = self.chosen(mine, keep == Keep::Theirs);
            self.set(value, dot);
        }
    }
}

/// Which tab: its URL, and which copy of that URL in the set (0 for the first).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
struct TabKey {
    url: String,
    n: u32,
}

fn keys(tabs: &[TabEntry]) -> Vec<TabKey> {
    let mut seen: HashMap<&str, u32> = HashMap::new();
    tabs.iter()
        .map(|tab| {
            let n = seen.entry(tab.url.as_str()).or_default();
            let key = TabKey {
                url: tab.url.as_str().to_owned(),
                n: *n,
            };
            *n += 1;
            key
        })
        .collect()
}

fn titles(set: &TabSet) -> HashMap<TabKey, Option<String>> {
    keys(&set.tabs)
        .into_iter()
        .zip(set.tabs.iter().map(|tab| tab.title.clone()))
        .collect()
}

fn browser_name(target: &LaunchTarget) -> Option<String> {
    target.browser.as_ref().map(ToString::to_string)
}

fn parse_browser(name: &Option<String>) -> Result<Option<BrowserKind>, Error> {
    name.as_deref()
        .map(|name| name.parse().map_err(Error::Corrupt))
        .transpose()
}

fn parse_url(url: &str) -> Result<Url, Error> {
    Url::parse(url).map_err(|e| Error::Corrupt(format!("url {url:?}: {e}")))
}

/// The merge state of one set. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replica {
    pub id: Uuid,
    clock: Clock,
    name: Register<String>,
    color: Register<Option<String>>,
    browser: Register<Option<String>>,
    profile: Register<Option<String>>,
    alive: Register<bool>,
    #[serde(with = "tab_map")]
    tabs: BTreeMap<TabKey, Register<Option<String>>>,
    order: Register<Vec<TabKey>>,
    /// For display only: when and where the set last changed.
    edited_at: i64,
    edited_by: DeviceId,
}

impl Replica {
    /// A new set, written once by `set.updated_by`.
    pub fn create(set: &TabSet) -> Self {
        Self::snapshot(set, 1)
    }

    /// A set saved before version counters: its stamp becomes its one write.
    /// Two devices with the same copy get the same replica.
    pub fn legacy(set: &TabSet) -> Self {
        Self::snapshot(
            set,
            u64::try_from(set.updated_at.timestamp_millis()).unwrap_or(0),
        )
    }

    fn snapshot(set: &TabSet, counter: u64) -> Self {
        let dot = Dot {
            counter,
            device: set.updated_by,
        };
        let keys = keys(&set.tabs);
        Self {
            id: set.id,
            clock: Clock(BTreeMap::from([(dot.device, counter)])),
            name: Register::new(set.name.clone(), dot),
            color: Register::new(set.color.clone(), dot),
            browser: Register::new(browser_name(&set.target), dot),
            profile: Register::new(set.target.profile.clone(), dot),
            alive: Register::new(!set.deleted, dot),
            tabs: keys
                .iter()
                .cloned()
                .zip(
                    set.tabs
                        .iter()
                        .map(|tab| Register::new(tab.title.clone(), dot)),
                )
                .collect(),
            order: Register::new(keys, dot),
            edited_at: set.updated_at.timestamp_millis(),
            edited_by: set.updated_by,
        }
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Whether any value has siblings that disagree.
    pub fn has_conflicts(&self) -> bool {
        self.name.is_conflict()
            || self.color.is_conflict()
            || self.browser.is_conflict()
            || self.profile.is_conflict()
            || self.alive.is_conflict()
            || self.tabs.values().any(Register::is_conflict)
    }

    /// A local edit from `shown` (what this device showed) to `next`.
    pub fn edit(&self, shown: &TabSet, next: &TabSet, device: DeviceId, at: DateTime<Utc>) -> Self {
        let mut out = self.clone();
        let dot = out.clock.next(device);
        out.name.write(&shown.name, next.name.clone(), dot);
        out.color.write(&shown.color, next.color.clone(), dot);
        out.browser.write(
            &browser_name(&shown.target),
            browser_name(&next.target),
            dot,
        );
        out.profile
            .write(&shown.target.profile, next.target.profile.clone(), dot);
        out.alive.set(true, dot);

        let shown_titles = titles(shown);
        let next_keys = keys(&next.tabs);
        let mut tabs = BTreeMap::new();
        let mut tabs_changed = false;
        for (key, tab) in next_keys.iter().zip(&next.tabs) {
            let register = match self.tabs.get(key) {
                Some(register) => {
                    let mut register = register.clone();
                    let mine = shown_titles
                        .get(key)
                        .cloned()
                        .unwrap_or_else(|| register.newest().clone());
                    tabs_changed |= tab.title != mine;
                    register.write(&mine, tab.title.clone(), dot);
                    register
                }
                None => {
                    tabs_changed = true;
                    Register::new(tab.title.clone(), dot)
                }
            };
            tabs.insert(key.clone(), register);
        }
        out.tabs = tabs;

        // Writing the order with every tab change lets the other side place
        // this side's tabs, even ones it removed while this side edited them.
        if tabs_changed || next_keys != keys(&shown.tabs) || out.order.0.len() > 1 {
            out.order.set(next_keys, dot);
        }
        out.edited_at = at.timestamp_millis();
        out.edited_by = device;
        out
    }

    /// A local delete. The tabs stay, so a conflict can bring the set back.
    pub fn delete(&self, device: DeviceId, at: DateTime<Utc>) -> Self {
        let mut out = self.clone();
        let dot = out.clock.next(device);
        out.alive.set(false, dot);
        out.edited_at = at.timestamp_millis();
        out.edited_by = device;
        out
    }

    /// Both copies' writes. The same whichever side merges, and merging a
    /// copy already seen changes nothing.
    pub fn merge(&self, other: &Replica) -> Self {
        let (ours, theirs) = (&self.clock, &other.clock);
        let empty = Register(Vec::new());
        let mut tabs = BTreeMap::new();
        for key in self.tabs.keys().chain(other.tabs.keys()) {
            if tabs.contains_key(key) {
                continue;
            }
            let mine = self.tabs.get(key).unwrap_or(&empty);
            let other_tab = other.tabs.get(key).unwrap_or(&empty);
            let merged = mine.merge(ours, other_tab, theirs);
            if !merged.0.is_empty() {
                tabs.insert(key.clone(), merged);
            }
        }

        let (edited_at, edited_by) =
            (self.edited_at, self.edited_by).max((other.edited_at, other.edited_by));
        Self {
            id: self.id,
            clock: ours.join(theirs),
            name: field(&self.name, ours, &other.name, theirs),
            color: field(&self.color, ours, &other.color, theirs),
            browser: field(&self.browser, ours, &other.browser, theirs),
            profile: field(&self.profile, ours, &other.profile, theirs),
            alive: field(&self.alive, ours, &other.alive, theirs),
            tabs,
            order: field(&self.order, ours, &other.order, theirs),
            edited_at,
            edited_by,
        }
    }

    /// Whether a copy from another device can be shown: a name, a known
    /// browser and valid URLs.
    pub fn validate(&self) -> Result<(), Error> {
        let registers_present = [
            self.name.0.len(),
            self.color.0.len(),
            self.browser.0.len(),
            self.profile.0.len(),
            self.alive.0.len(),
            self.order.0.len(),
        ];
        if registers_present.contains(&0) || self.tabs.values().any(|r| r.0.is_empty()) {
            return Err(Error::Corrupt(format!(
                "set {} has an empty value",
                self.id
            )));
        }
        if self.name.0.iter().any(|(name, _)| name.trim().is_empty()) {
            return Err(Error::EmptyName);
        }
        for (browser, _) in &self.browser.0 {
            parse_browser(browser)?;
        }
        for key in self.tabs.keys() {
            parse_url(&key.url)?;
        }
        DateTime::from_timestamp_millis(self.edited_at)
            .ok_or_else(|| Error::Corrupt(format!("edited_at {}", self.edited_at)))?;
        Ok(())
    }

    /// The set to show. Where values conflict, `shown`'s value stays.
    pub fn materialize(&self, shown: Option<&TabSet>) -> Result<TabSet, Error> {
        self.view(shown, false)
    }

    fn view(&self, shown: Option<&TabSet>, theirs: bool) -> Result<TabSet, Error> {
        fn pick<T: Clone + PartialEq>(register: &Register<T>, mine: Option<T>, theirs: bool) -> T {
            match mine {
                Some(mine) => register.chosen(&mine, theirs),
                None => register.newest().clone(),
            }
        }
        let shown_titles = shown.map(titles).unwrap_or_default();
        let tabs = self
            .order()
            .into_iter()
            .enumerate()
            .map(|(position, key)| {
                let register = &self.tabs[&key];
                Ok(TabEntry {
                    url: parse_url(&key.url)?,
                    title: pick(register, shown_titles.get(&key).cloned(), theirs),
                    position: u32::try_from(position).expect("more than u32::MAX tabs"),
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;

        Ok(TabSet {
            id: self.id,
            name: pick(&self.name, shown.map(|s| s.name.clone()), theirs),
            color: pick(&self.color, shown.map(|s| s.color.clone()), theirs),
            tabs,
            target: LaunchTarget {
                browser: parse_browser(&pick(
                    &self.browser,
                    shown.map(|s| browser_name(&s.target)),
                    theirs,
                ))?,
                profile: pick(
                    &self.profile,
                    shown.map(|s| s.target.profile.clone()),
                    theirs,
                ),
            },
            updated_at: DateTime::from_timestamp_millis(self.edited_at)
                .ok_or_else(|| Error::Corrupt(format!("edited_at {}", self.edited_at)))?,
            updated_by: self.edited_by,
            deleted: !pick(&self.alive, shown.map(|s| !s.deleted), theirs),
        })
    }

    /// The tabs in order: the newest order, with tabs only the other orders
    /// have placed after the tab they followed there.
    fn order(&self) -> Vec<TabKey> {
        let mut out: Vec<TabKey> = Vec::with_capacity(self.tabs.len());
        let mut placed: BTreeSet<&TabKey> = BTreeSet::new();
        for (order, _) in self.order.0.iter().rev() {
            let mut previous: Option<usize> = None;
            for key in order {
                if !self.tabs.contains_key(key) {
                    continue;
                }
                if placed.insert(key) {
                    let at = previous.map_or(0, |i| i + 1);
                    out.insert(at, key.clone());
                    previous = Some(at);
                } else {
                    previous = out.iter().position(|k| k == key);
                }
            }
        }
        for key in self.tabs.keys() {
            if !placed.contains(key) {
                out.push(key.clone());
            }
        }
        out
    }

    /// What waits to be settled, as this device shows it.
    pub fn conflicts(&self, shown: &TabSet) -> Vec<Conflict> {
        let mut out = Vec::new();
        if self.alive.is_conflict() {
            out.push(Conflict::Deleted {
                here: shown.deleted,
            });
        }
        if self.name.is_conflict() {
            out.push(Conflict::Name {
                mine: shown.name.clone(),
                theirs: self.name.theirs(&shown.name).clone(),
            });
        }
        if self.color.is_conflict() {
            out.push(Conflict::Color {
                mine: shown.color.clone(),
                theirs: self.color.theirs(&shown.color).clone(),
            });
        }
        if self.browser.is_conflict() {
            let mine = browser_name(&shown.target);
            out.push(Conflict::Browser {
                mine: shown.target.browser.clone(),
                theirs: parse_browser(self.browser.theirs(&mine)).ok().flatten(),
            });
        }
        if self.profile.is_conflict() {
            out.push(Conflict::Profile {
                mine: shown.target.profile.clone(),
                theirs: self.profile.theirs(&shown.target.profile).clone(),
            });
        }
        for (key, tab) in keys(&shown.tabs).iter().zip(&shown.tabs) {
            if let Some(register) = self.tabs.get(key)
                && register.is_conflict()
            {
                out.push(Conflict::TabTitle {
                    url: tab.url.clone(),
                    mine: tab.title.clone(),
                    theirs: register.theirs(&tab.title).clone(),
                });
            }
        }
        out
    }

    /// Settles every conflict with one new write, which every device then
    /// takes over the values it replaced. With [`Keep::Both`], also returns
    /// their version as a new live set to save.
    pub fn resolve(
        &self,
        shown: &TabSet,
        keep: Keep,
        device: DeviceId,
        at: DateTime<Utc>,
    ) -> (Self, Option<TabSet>) {
        let copy = (keep == Keep::Both)
            .then(|| self.view(Some(shown), true).ok())
            .flatten()
            .map(|theirs| TabSet {
                id: Uuid::now_v7(),
                updated_at: at,
                updated_by: device,
                deleted: false,
                ..theirs
            });

        let mut out = self.clone();
        let dot = out.clock.next(device);
        out.name.settle(&shown.name, keep, dot);
        out.color.settle(&shown.color, keep, dot);
        out.browser.settle(&browser_name(&shown.target), keep, dot);
        out.profile.settle(&shown.target.profile, keep, dot);
        out.alive.settle(&!shown.deleted, keep, dot);
        let shown_titles = titles(shown);
        for (key, register) in &mut out.tabs {
            let mine = shown_titles
                .get(key)
                .cloned()
                .unwrap_or_else(|| register.newest().clone());
            register.settle(&mine, keep, dot);
        }
        out.edited_at = at.timestamp_millis();
        out.edited_by = device;
        (out, copy)
    }
}

/// A field merged from both sides. Never empty: if both sides somehow
/// replaced each other's value, the newest stays.
fn field<T: Clone + PartialEq>(
    mine: &Register<T>,
    ours: &Clock,
    other: &Register<T>,
    theirs: &Clock,
) -> Register<T> {
    let merged = mine.merge(ours, other, theirs);
    if !merged.0.is_empty() {
        return merged;
    }
    let newest = mine.0.iter().chain(&other.0).max_by_key(|(_, dot)| *dot);
    Register(newest.cloned().into_iter().collect())
}

/// JSON has no struct map keys: tabs travel as a list of pairs.
mod tab_map {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serializer};

    use super::{Register, TabKey};

    type Tabs = BTreeMap<TabKey, Register<Option<String>>>;

    pub fn serialize<S: Serializer>(tabs: &Tabs, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(tabs.iter())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Tabs, D::Error> {
        let pairs: Vec<(TabKey, Register<Option<String>>)> = Vec::deserialize(deserializer)?;
        Ok(pairs.into_iter().collect())
    }
}
