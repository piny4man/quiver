//! The merge of two versions of one set, without a database.
//!
//! Every test plays two or three devices that edit the same set while apart,
//! then meet. Times are passed in, so a device can have a wrong clock.

use chrono::{DateTime, Utc};
use quiver_core::{Conflict, DeviceId, Keep, Replica, TabEntry, TabSet};
use url::Url;
use uuid::Uuid;

fn tab(url: &str) -> TabEntry {
    TabEntry::new(Url::parse(url).unwrap())
}

fn titled(url: &str, title: &str) -> TabEntry {
    TabEntry {
        title: Some(title.into()),
        ..tab(url)
    }
}

fn at(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(millis).unwrap()
}

fn device(n: u128) -> DeviceId {
    DeviceId(Uuid::from_u128(n))
}

fn urls(set: &TabSet) -> Vec<&str> {
    set.tabs.iter().map(|t| t.url.as_str()).collect()
}

/// One device's copy of the set: its merge state and what it shows.
#[derive(Clone)]
struct Device {
    id: DeviceId,
    replica: Replica,
    shown: TabSet,
}

impl Device {
    /// The first device, creating a set with three tabs at time 1000.
    fn creator() -> Self {
        let id = device(1);
        let set = TabSet {
            id: Uuid::from_u128(99),
            name: "Work".into(),
            color: Some("teal".into()),
            tabs: vec![
                tab("https://a.example/"),
                tab("https://b.example/"),
                tab("https://c.example/"),
            ],
            target: Default::default(),
            updated_at: at(1_000),
            updated_by: id,
            deleted: false,
        };
        let replica = Replica::create(&set);
        let shown = replica.materialize(None).unwrap();
        Self { id, replica, shown }
    }

    /// Another device that has received this one's copy.
    fn copy_to(&self, id: DeviceId) -> Self {
        Self { id, ..self.clone() }
    }

    fn edit(&mut self, millis: i64, change: impl FnOnce(&mut TabSet)) {
        let mut next = self.shown.clone();
        change(&mut next);
        self.replica = self.replica.edit(&self.shown, &next, self.id, at(millis));
        self.shown = self.replica.materialize(Some(&self.shown)).unwrap();
    }

    fn delete(&mut self, millis: i64) {
        self.replica = self.replica.delete(self.id, at(millis));
        self.shown = self.replica.materialize(Some(&self.shown)).unwrap();
    }

    fn receive(&mut self, other: &Device) {
        self.replica = self.replica.merge(&other.replica);
        self.shown = self.replica.materialize(Some(&self.shown)).unwrap();
    }

    fn conflicts(&self) -> Vec<Conflict> {
        self.replica.conflicts(&self.shown)
    }

    fn resolve(&mut self, millis: i64, keep: Keep) -> Option<TabSet> {
        let (replica, copy) = self.replica.resolve(&self.shown, keep, self.id, at(millis));
        self.replica = replica;
        self.shown = self.replica.materialize(Some(&self.shown)).unwrap();
        copy
    }
}

/// Both devices send their copy to the other.
fn meet(a: &mut Device, b: &mut Device) {
    let from_a = a.clone();
    a.receive(b);
    b.receive(&from_a);
}

fn pair() -> (Device, Device) {
    let a = Device::creator();
    let b = a.copy_to(device(2));
    (a, b)
}

#[test]
fn tabs_added_on_both_sides_are_both_kept_without_a_conflict() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.tabs.push(tab("https://from-a.example/")));
    b.edit(2_000, |s| s.tabs.push(tab("https://from-b.example/")));

    meet(&mut a, &mut b);

    assert_eq!(a.shown.tabs, b.shown.tabs);
    let urls = urls(&a.shown);
    assert!(urls.contains(&"https://from-a.example/"));
    assert!(urls.contains(&"https://from-b.example/"));
    assert_eq!(urls.len(), 5);
    assert!(a.conflicts().is_empty());
    assert!(b.conflicts().is_empty());
}

#[test]
fn a_rename_on_one_side_and_a_color_on_the_other_are_both_kept() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.name = "Job".into());
    b.edit(2_000, |s| s.color = Some("plum".into()));

    meet(&mut a, &mut b);

    for device in [&a, &b] {
        assert_eq!(device.shown.name, "Job");
        assert_eq!(device.shown.color.as_deref(), Some("plum"));
        assert!(device.conflicts().is_empty());
    }
}

#[test]
fn different_renames_are_one_conflict_and_each_side_shows_its_own() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.name = "Job".into());
    b.edit(2_000, |s| s.name = "Office".into());

    meet(&mut a, &mut b);

    assert_eq!(a.shown.name, "Job");
    assert_eq!(b.shown.name, "Office");
    assert_eq!(
        a.conflicts(),
        vec![Conflict::Name {
            mine: "Job".into(),
            theirs: "Office".into(),
        }]
    );
    assert_eq!(b.conflicts().len(), 1);
}

#[test]
fn the_same_rename_on_both_sides_is_no_conflict() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.name = "Job".into());
    b.edit(2_000, |s| s.name = "Job".into());

    meet(&mut a, &mut b);

    assert!(a.conflicts().is_empty());
    assert!(b.conflicts().is_empty());
}

#[test]
fn resolving_on_one_device_settles_the_conflict_on_every_device() {
    let (mut a, mut b) = pair();
    let mut c = a.copy_to(device(3));
    a.edit(2_000, |s| s.name = "Job".into());
    b.edit(2_000, |s| s.name = "Office".into());
    meet(&mut a, &mut b);
    meet(&mut b, &mut c);

    a.resolve(3_000, Keep::Theirs);
    meet(&mut a, &mut b);
    meet(&mut b, &mut c);

    for device in [&a, &b, &c] {
        assert_eq!(device.shown.name, "Office");
        assert!(device.conflicts().is_empty());
    }
}

#[test]
fn keep_both_makes_a_copy_with_their_version() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.name = "Job".into());
    b.edit(2_000, |s| s.name = "Office".into());
    meet(&mut a, &mut b);

    let copy = a.resolve(3_000, Keep::Both).expect("a copy");

    assert_eq!(a.shown.name, "Job");
    assert_eq!(copy.name, "Office");
    assert_ne!(copy.id, a.shown.id);
    assert!(a.conflicts().is_empty());
}

#[test]
fn a_tab_removed_on_one_side_is_removed() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| {
        s.tabs.remove(1);
    });
    b.edit(2_000, |s| s.name = "Job".into());

    meet(&mut a, &mut b);

    for device in [&a, &b] {
        assert_eq!(
            urls(&device.shown),
            ["https://a.example/", "https://c.example/"]
        );
    }
}

#[test]
fn the_same_tab_titled_differently_is_a_conflict() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.tabs[0].title = Some("Alpha".into()));
    b.edit(2_000, |s| s.tabs[0].title = Some("First".into()));

    meet(&mut a, &mut b);

    assert_eq!(
        a.conflicts(),
        vec![Conflict::TabTitle {
            url: Url::parse("https://a.example/").unwrap(),
            mine: Some("Alpha".into()),
            theirs: Some("First".into()),
        }]
    );
    assert_eq!(b.shown.tabs[0].title.as_deref(), Some("First"));
}

#[test]
fn a_tab_edited_on_one_side_and_removed_on_the_other_is_kept() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.tabs[1] = titled("https://b.example/", "Kept"));
    b.edit(2_000, |s| {
        s.tabs.remove(1);
    });

    meet(&mut a, &mut b);

    assert_eq!(a.shown.tabs, b.shown.tabs);
    assert_eq!(a.shown.tabs[1].title.as_deref(), Some("Kept"));
}

#[test]
fn new_tabs_from_the_other_side_go_after_the_tab_they_followed() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| s.tabs.reverse());
    b.edit(2_000, |s| s.tabs.insert(1, tab("https://new.example/")));

    meet(&mut a, &mut b);

    assert_eq!(a.shown.tabs, b.shown.tabs);
    let urls = urls(&a.shown);
    let after = urls
        .iter()
        .position(|u| *u == "https://a.example/")
        .unwrap();
    assert_eq!(urls[after + 1], "https://new.example/");
    assert!(a.conflicts().is_empty());
}

#[test]
fn a_delete_on_one_side_and_an_edit_on_the_other_is_a_conflict() {
    let (mut a, mut b) = pair();
    a.delete(2_000);
    b.edit(2_000, |s| s.tabs.push(tab("https://more.example/")));

    meet(&mut a, &mut b);

    assert!(a.shown.deleted);
    assert!(!b.shown.deleted);
    assert_eq!(a.conflicts(), vec![Conflict::Deleted { here: true }]);
    assert_eq!(b.conflicts(), vec![Conflict::Deleted { here: false }]);
}

#[test]
fn keep_theirs_on_a_delete_conflict_brings_the_set_back_with_their_edits() {
    let (mut a, mut b) = pair();
    a.delete(2_000);
    b.edit(2_000, |s| s.tabs.push(tab("https://more.example/")));
    meet(&mut a, &mut b);

    a.resolve(3_000, Keep::Theirs);
    meet(&mut a, &mut b);

    for device in [&a, &b] {
        assert!(!device.shown.deleted);
        assert_eq!(device.shown.tabs.len(), 4);
        assert!(device.conflicts().is_empty());
    }
}

#[test]
fn a_delete_that_saw_the_edit_wins_without_a_conflict() {
    let (mut a, mut b) = pair();
    b.edit(2_000, |s| s.name = "Job".into());
    a.receive(&b);
    a.delete(3_000);

    b.receive(&a);

    assert!(b.shown.deleted);
    assert!(b.conflicts().is_empty());
}

#[test]
fn a_change_that_saw_the_other_wins_whatever_the_clocks_say() {
    let (mut a, mut b) = pair();
    // A's clock is decades ahead, B's is behind the creation time.
    a.edit(4_000_000_000_000, |s| s.name = "From the future".into());
    b.receive(&a);
    b.edit(500, |s| s.name = "Fixed".into());

    a.receive(&b);

    for device in [&a, &b] {
        assert_eq!(device.shown.name, "Fixed");
        assert!(device.conflicts().is_empty());
    }
}

#[test]
fn concurrent_edits_are_found_even_when_one_clock_is_far_ahead() {
    let (mut a, mut b) = pair();
    a.edit(4_000_000_000_000, |s| s.name = "Job".into());
    b.edit(2_000, |s| s.name = "Office".into());

    meet(&mut a, &mut b);

    assert_eq!(a.conflicts().len(), 1);
    assert_eq!(b.shown.name, "Office");
}

#[test]
fn merging_is_idempotent_and_the_same_on_both_sides() {
    let (mut a, mut b) = pair();
    a.edit(2_000, |s| {
        s.name = "Job".into();
        s.tabs.push(tab("https://x.example/"));
    });
    b.edit(2_000, |s| {
        s.color = None;
        s.tabs.remove(0);
    });

    let ab = a.replica.merge(&b.replica);
    let ba = b.replica.merge(&a.replica);

    assert_eq!(ab, ba);
    assert_eq!(ab.merge(&b.replica), ab);
    assert_eq!(ab.merge(&ab), ab);
}

#[test]
fn an_older_copy_changes_nothing() {
    let (mut a, b) = pair();
    a.edit(2_000, |s| s.name = "Job".into());

    let merged = a.replica.merge(&b.replica);

    assert_eq!(merged, a.replica);
    assert!(b.replica.clock().le(a.replica.clock()));
    assert!(!a.replica.clock().le(b.replica.clock()));
}

#[test]
fn copies_from_before_version_counters_agree_when_they_match() {
    let set = Device::creator().shown;

    let here = Replica::legacy(&set);
    let there = Replica::legacy(&set);

    assert_eq!(here, there);
    assert_eq!(here.merge(&there), here);
    assert_eq!(here.materialize(None).unwrap(), set);
}

#[test]
fn a_set_with_an_empty_name_is_invalid() {
    let mut a = Device::creator();
    a.edit(2_000, |s| s.name = "  ".into());

    assert!(a.replica.validate().is_err());
}
