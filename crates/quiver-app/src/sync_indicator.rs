//! The sidebar's sync indicator: "Syncing…" while a sync runs, then when the
//! last one finished or why it failed. Hidden while sync is off.
//!
//! It is its own component so its updates never re-render the set list.

use std::collections::HashMap;
use std::rc::Rc;

use chrono::{DateTime, Utc};
use freya::prelude::*;
use quiver_sync::{PeerStatus, SyncActivity};

use crate::backend::Backend;
use crate::devices::status_line;

#[derive(PartialEq)]
pub struct SyncIndicator {
    /// Opens the sync settings.
    on_open: EventHandler<()>,
}

impl SyncIndicator {
    pub fn new(on_open: EventHandler<()>) -> Self {
        Self { on_open }
    }
}

impl Component for SyncIndicator {
    fn render(&self) -> impl IntoElement {
        let backend = use_consume::<Rc<dyn Backend>>();
        let theme = use_theme();
        let mut activity = use_state({
            let backend = backend.clone();
            move || backend.sync_activity().borrow().clone()
        });
        let mut statuses = use_state({
            let backend = backend.clone();
            move || backend.device_statuses().borrow().clone()
        });
        use_future({
            let backend = backend.clone();
            move || {
                let mut changes = backend.sync_activity();
                async move {
                    loop {
                        activity.set_if_modified(changes.borrow_and_update().clone());
                        if changes.changed().await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        use_future({
            let backend = backend.clone();
            move || {
                let mut changes = backend.device_statuses();
                async move {
                    loop {
                        statuses.set_if_modified(changes.borrow_and_update().clone());
                        if changes.changed().await.is_err() {
                            return;
                        }
                    }
                }
            }
        });

        let Some((text, failed)) = summary(&activity.read(), &statuses.read(), Utc::now()) else {
            return rect().into_element();
        };
        let colors = theme.read().colors.clone();
        let on_open = self.on_open.clone();
        Button::new()
            .flat()
            .compact()
            .expanded()
            .on_press(move |_: Event<PressEventData>| on_open.call(()))
            .child(
                label()
                    .caption()
                    .width(Size::fill())
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(if failed {
                        colors.error
                    } else {
                        colors.text_secondary
                    })
                    .text(text),
            )
            .into_element()
    }
}

/// What the indicator says, and whether it is a failure. `None` hides it.
fn summary(
    activity: &SyncActivity,
    statuses: &HashMap<String, PeerStatus>,
    now: DateTime<Utc>,
) -> Option<(String, bool)> {
    match activity {
        SyncActivity::Off => None,
        SyncActivity::Syncing => Some(("Syncing…".into(), false)),
        SyncActivity::Failed(reason) => Some((format!("Could not sync: {reason}"), true)),
        SyncActivity::Idle => {
            let mut ids: Vec<_> = statuses.keys().collect();
            ids.sort();
            let all = PeerStatus {
                last_sync: statuses.values().filter_map(|s| s.last_sync).max(),
                error: ids.into_iter().find_map(|id| statuses[id].error.clone()),
            };
            Some(status_line(&all, now))
        }
    }
}
