//! Edits to one tab set. The editor owns a [`Draft`] and saves each change
//! by turning it back into a [`TabSet`] through [`Draft::apply`].

use quiver_core::{BrowserKind, TabEntry, TabSet};
use url::Url;

/// One tab row. `id` is a draft-local key so rows keep identity when reordered.
#[derive(Debug, Clone, PartialEq)]
pub struct DraftTab {
    pub id: usize,
    pub entry: TabEntry,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub name: String,
    pub color: Option<String>,
    pub browser: Option<BrowserKind>,
    pub profile: String,
    pub tabs: Vec<DraftTab>,
    next_id: usize,
}

impl Draft {
    pub fn from_set(set: &TabSet) -> Self {
        let mut tabs = set.tabs.clone();
        tabs.sort_by_key(|tab| tab.position);
        let tabs: Vec<_> = tabs
            .into_iter()
            .enumerate()
            .map(|(id, entry)| DraftTab { id, entry })
            .collect();
        Self {
            name: set.name.clone(),
            color: set.color.clone(),
            browser: set.target.browser.clone(),
            profile: set.target.profile.clone().unwrap_or_default(),
            next_id: tabs.len(),
            tabs,
        }
    }

    /// Parses `raw` (adding `https://` when it has no scheme) and appends it.
    pub fn add_tab(&mut self, raw: &str) -> Result<(), String> {
        let mut entry = TabEntry::new(parse_url(raw)?);
        entry.position = self.tabs.len() as u32;
        self.tabs.push(DraftTab {
            id: self.next_id,
            entry,
        });
        self.next_id += 1;
        Ok(())
    }

    pub fn remove_tab(&mut self, id: usize) {
        self.tabs.retain(|tab| tab.id != id);
        self.renumber();
    }

    /// Swaps the tab with its neighbour; `up` moves it towards the start.
    pub fn move_tab(&mut self, id: usize, up: bool) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let other = if up {
            index.checked_sub(1)
        } else {
            Some(index + 1).filter(|&i| i < self.tabs.len())
        };
        if let Some(other) = other {
            self.tabs.swap(index, other);
            self.renumber();
        }
    }

    /// Returns `base` with the draft's fields, or why it cannot be saved.
    pub fn apply(&self, base: &TabSet) -> Result<TabSet, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Name cannot be empty".into());
        }
        let profile = self.profile.trim();
        let mut set = base.clone();
        set.name = name.to_owned();
        set.color = self.color.clone();
        set.target.browser = self.browser.clone();
        set.target.profile = (!profile.is_empty()).then(|| profile.to_owned());
        set.tabs = self.tabs.iter().map(|tab| tab.entry.clone()).collect();
        Ok(set)
    }

    fn renumber(&mut self) {
        for (position, tab) in self.tabs.iter_mut().enumerate() {
            tab.entry.position = position as u32;
        }
    }
}

/// Parses user input as a URL, defaulting to `https://` like the CLI does.
pub fn parse_url(raw: &str) -> Result<Url, String> {
    let token = raw.trim();
    let candidate = if token.contains("://") {
        token.to_owned()
    } else {
        format!("https://{token}")
    };
    Url::parse(&candidate).map_err(|e| format!("invalid URL {token:?}: {e}"))
}

#[cfg(test)]
mod tests {
    use fixtures::sample_set;

    use super::*;

    mod fixtures {
        use quiver_core::{DeviceId, LaunchTarget, TabEntry, TabSet};
        use url::Url;

        pub fn sample_set() -> TabSet {
            TabSet {
                id: uuid::Uuid::now_v7(),
                name: "Work".into(),
                color: Some("#e5484d".into()),
                tabs: ["https://a.example/", "https://b.example/"]
                    .iter()
                    .enumerate()
                    .map(|(i, url)| TabEntry {
                        position: i as u32,
                        ..TabEntry::new(Url::parse(url).unwrap())
                    })
                    .collect(),
                target: LaunchTarget {
                    browser: Some(quiver_core::BrowserKind::Zen),
                    profile: Some("Work".into()),
                },
                updated_at: Default::default(),
                updated_by: DeviceId::new(),
                deleted: false,
            }
        }
    }

    fn urls(set: &TabSet) -> Vec<&str> {
        set.tabs.iter().map(|tab| tab.url.as_str()).collect()
    }

    #[test]
    fn round_trips_an_unchanged_set() {
        let set = sample_set();

        let saved = Draft::from_set(&set).apply(&set).unwrap();

        assert_eq!(saved, set);
    }

    #[test]
    fn add_tab_defaults_to_https_and_rejects_garbage() {
        let set = sample_set();
        let mut draft = Draft::from_set(&set);

        draft.add_tab("  c.example/docs ").unwrap();
        let error = draft.add_tab("http://").unwrap_err();

        assert!(error.starts_with("invalid URL"), "{error}");
        let saved = draft.apply(&set).unwrap();
        assert_eq!(
            urls(&saved),
            [
                "https://a.example/",
                "https://b.example/",
                "https://c.example/docs"
            ]
        );
        assert_eq!(saved.tabs[2].position, 2);
    }

    #[test]
    fn move_and_remove_renumber_positions() {
        let set = sample_set();
        let mut draft = Draft::from_set(&set);
        draft.add_tab("c.example").unwrap();
        let [first, _, third] = [0, 1, 2].map(|i| draft.tabs[i].id);

        draft.move_tab(third, true);
        draft.move_tab(first, true);
        draft.remove_tab(first);

        let saved = draft.apply(&set).unwrap();
        assert_eq!(urls(&saved), ["https://c.example/", "https://b.example/"]);
        assert_eq!(
            saved.tabs.iter().map(|t| t.position).collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn apply_trims_fields_and_clears_blank_profile() {
        let set = sample_set();
        let mut draft = Draft::from_set(&set);
        draft.name = "  Reading ".into();
        draft.profile = "   ".into();
        draft.browser = None;
        draft.color = None;

        let saved = draft.apply(&set).unwrap();

        assert_eq!(saved.name, "Reading");
        assert_eq!(saved.target.profile, None);
        assert_eq!(saved.target.browser, None);
        assert_eq!(saved.color, None);
    }

    #[test]
    fn apply_rejects_a_blank_name() {
        let set = sample_set();
        let mut draft = Draft::from_set(&set);
        draft.name = " ".into();

        assert_eq!(draft.apply(&set).unwrap_err(), "Name cannot be empty");
    }
}
