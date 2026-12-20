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

        let Some((text, tone)) = summary(&activity.read(), &statuses.read(), Utc::now()) else {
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
                    .color(match tone {
                        Tone::Quiet => colors.text_secondary,
                        Tone::Busy => colors.warning,
                        Tone::Failed => colors.error,
                    })
                    .text(text),
            )
            .into_element()
    }
}

/// How the indicator's text is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    /// Nothing running: the last sync's time.
    Quiet,
    /// A sync is running.
    Busy,
    Failed,
}

/// What the indicator says, and its tone. `None` hides it.
fn summary(
    activity: &SyncActivity,
    statuses: &HashMap<String, PeerStatus>,
    now: DateTime<Utc>,
) -> Option<(String, Tone)> {
    match activity {
        SyncActivity::Off => None,
        SyncActivity::Syncing => Some(("Syncing…".into(), Tone::Busy)),
        SyncActivity::Failed(reason) => Some((format!("Could not sync: {reason}"), Tone::Failed)),
        SyncActivity::Idle => {
            let mut ids: Vec<_> = statuses.keys().collect();
            ids.sort();
            let all = PeerStatus {
                last_sync: statuses.values().filter_map(|s| s.last_sync).max(),
                error: ids.into_iter().find_map(|id| statuses[id].error.clone()),
            };
            let (text, failed) = status_line(&all, now);
            Some((text, if failed { Tone::Failed } else { Tone::Quiet }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary_of(activity: SyncActivity) -> (String, Tone) {
        summary(&activity, &HashMap::new(), Utc::now()).expect("shown")
    }

    #[test]
    fn a_running_sync_is_shown_as_busy() {
        assert_eq!(
            summary_of(SyncActivity::Syncing),
            ("Syncing…".into(), Tone::Busy)
        );
    }

    #[test]
    fn a_failed_sync_is_shown_as_failed() {
        let (text, tone) = summary_of(SyncActivity::Failed("offline".into()));

        assert_eq!(text, "Could not sync: offline");
        assert_eq!(tone, Tone::Failed);
    }

    #[test]
    fn hides_while_sync_is_off() {
        assert!(summary(&SyncActivity::Off, &HashMap::new(), Utc::now()).is_none());
    }
}
