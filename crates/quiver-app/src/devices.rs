//! Settings → Sync → Devices: the paired devices, how the last sync with each
//! went, whether the change queue is reachable, and one-time tickets to pair
//! a new one.
//!
//! Pairing is two steps on two screens: "Add a device" here makes a ticket,
//! and the other device pastes it into "Pair". Both then sync with each other.

use std::rc::Rc;

use chrono::{DateTime, Utc};
use freya::prelude::*;
use quiver_sync::{PeerStatus, QueueStatus};

use crate::backend::{Backend, Device};
use crate::icons::{Icon, IconButton};
use crate::layout::{GAP, GAP_SECTION, GAP_SMALL, GAP_TIGHT};

/// Result of the last device action, shown under the section.
#[derive(Clone, PartialEq)]
enum Notice {
    Info(String),
    Error(String),
}

/// The ticket this device offers to another one.
#[derive(Clone, PartialEq)]
enum Invite {
    Hidden,
    Making,
    Ready(String),
}

/// Whether a ticket from another device is being redeemed.
#[derive(Clone, Copy, PartialEq)]
enum Pairing {
    Idle,
    Busy,
}

#[derive(PartialEq)]
pub struct DevicesSection {
    key: DiffKey,
}

impl DevicesSection {
    pub fn new() -> Self {
        Self { key: DiffKey::None }
    }
}

impl KeyExt for DevicesSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DevicesSection {
    fn render(&self) -> impl IntoElement {
        let backend = use_consume::<Rc<dyn Backend>>();
        let theme = use_theme();
        let mut devices = use_state({
            let backend = backend.clone();
            move || backend.devices()
        });
        let mut queue = use_state({
            let backend = backend.clone();
            move || backend.queue_status().borrow().clone()
        });
        let mut invite = use_state(|| Invite::Hidden);
        let mut ticket = use_state(String::new);
        let mut pairing = use_state(|| Pairing::Idle);
        let mut notice = use_state(|| None::<Notice>);
        // Tasks live in this section's scope, so they survive the button that started them.
        let scope = current_scope_id();
        // Reload when a device pairs or a sync with one ends.
        use_future({
            let backend = backend.clone();
            move || {
                let backend = backend.clone();
                let mut statuses = backend.device_statuses();
                async move {
                    while statuses.changed().await.is_ok() {
                        devices.set(backend.devices());
                    }
                }
            }
        });

        use_future({
            let backend = backend.clone();
            move || {
                let mut status = backend.queue_status();
                async move {
                    while status.changed().await.is_ok() {
                        let now = status.borrow_and_update().clone();
                        queue.set(now);
                    }
                }
            }
        });

        let reload = {
            let backend = backend.clone();
            move || devices.set(backend.devices())
        };

        let on_add = {
            let backend = backend.clone();
            move |_: Event<PressEventData>| {
                let making = backend.invite();
                invite.set(Invite::Making);
                spawn_in_scope(
                    async move {
                        match making.await {
                            Ok(text) => invite.set(Invite::Ready(text)),
                            Err(e) => {
                                invite.set(Invite::Hidden);
                                notice.set(Some(Notice::Error(format!(
                                    "Could not make a ticket: {e}"
                                ))));
                            }
                        }
                    },
                    scope,
                );
            }
        };
        let on_copy = {
            let backend = backend.clone();
            move |_: Event<PressEventData>| {
                let Invite::Ready(text) = invite.peek().clone() else {
                    return;
                };
                let copied = match backend.copy(text) {
                    Ok(()) => Notice::Info("Copied the ticket".into()),
                    Err(e) => Notice::Error(format!("Could not copy: {e}")),
                };
                notice.set(Some(copied));
            }
        };
        let pair = {
            let backend = backend.clone();
            let reload = reload.clone();
            move |raw: String| {
                let text = raw.trim().to_owned();
                if text.is_empty() {
                    return notice.set(Some(Notice::Error(
                        "Paste the ticket from the other device first".into(),
                    )));
                }
                let joining = backend.join(&text);
                pairing.set(Pairing::Busy);
                notice.set(Some(Notice::Info("Pairing…".into())));
                let mut reload = reload.clone();
                spawn_in_scope(
                    async move {
                        let result = match joining.await {
                            Ok(name) => {
                                ticket.set(String::new());
                                reload();
                                Notice::Info(format!("Paired with {name}"))
                            }
                            Err(e) => Notice::Error(format!("Could not pair: {e}")),
                        };
                        notice.set(Some(result));
                        pairing.set(Pairing::Idle);
                    },
                    scope,
                );
            }
        };
        let on_pair = {
            let mut pair = pair.clone();
            move |_: Event<PressEventData>| {
                let raw = ticket.peek().clone();
                pair(raw);
            }
        };
        let on_rename = {
            let backend = backend.clone();
            let mut reload = reload.clone();
            move |(id, name): (String, Option<String>)| {
                match backend.rename_device(&id, name.as_deref()) {
                    Ok(()) => notice.set(None),
                    Err(e) => notice.set(Some(Notice::Error(format!("Could not rename: {e}")))),
                }
                reload();
            }
        };
        let on_remove = {
            let mut reload = reload.clone();
            move |id: String| {
                match backend.remove_device(&id) {
                    Ok(()) => notice.set(Some(Notice::Info("Removed the device".into()))),
                    Err(e) => notice.set(Some(Notice::Error(format!("Could not remove: {e}")))),
                }
                reload();
            }
        };

        let colors = theme.read().colors.clone();
        let now = Utc::now();
        let rows = match &*devices.read() {
            Ok(list) if list.is_empty() => vec![
                label()
                    .caption()
                    .color(colors.text_secondary)
                    .text("No other devices yet.")
                    .into_element(),
            ],
            Ok(list) => list
                .iter()
                .map(|device| {
                    DeviceRow::new(device.clone(), now, on_rename.clone(), on_remove.clone())
                        .key(&device.id)
                        .into_element()
                })
                .collect(),
            Err(e) => vec![
                label()
                    .color(colors.error)
                    .text(format!("Could not list the devices: {e}"))
                    .into_element(),
            ],
        };
        let queue_row = queue.read().clone().map(|status| {
            let (line, failed) = queue_line(&status, now);
            rect()
                .width(Size::fill())
                .spacing(GAP_TIGHT)
                .child("Change queue")
                .child(
                    label()
                        .caption()
                        .color(if failed {
                            colors.error
                        } else {
                            colors.text_secondary
                        })
                        .text(line),
                )
        });
        let offer =
            match invite.read().clone() {
                Invite::Hidden => Button::new()
                    .outline()
                    .on_press(on_add)
                    .child("Add a device")
                    .into_element(),
                Invite::Making => label()
                    .color(colors.text_secondary)
                    .text("Making a ticket…")
                    .into_element(),
                Invite::Ready(text) => rect()
                    .width(Size::fill())
                    .spacing(GAP_SMALL)
                    .child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::Flex)
                            .cross_align(Alignment::Center)
                            .spacing(GAP)
                            .child(
                                label()
                                    .width(Size::flex(1.))
                                    .font_family("monospace")
                                    .text(text),
                            )
                            .child(Button::new().filled().on_press(on_copy).child("Copy")),
                    )
                    .child(label().caption().color(colors.text_secondary).text(
                        "Paste this ticket on the other device. It works once, for 10 minutes.",
                    ))
                    .into_element(),
            };
        let busy = *pairing.read() == Pairing::Busy;
        let notice_line = notice.read().clone().map(|notice| match notice {
            Notice::Info(text) => label().color(colors.text_secondary).text(text),
            Notice::Error(text) => label().color(colors.error).text(text),
        });

        rect()
            .width(Size::fill())
            .spacing(GAP_SECTION)
            .child(label().subtitle().text("Devices"))
            .children(rows)
            .maybe_child(queue_row)
            .child(offer)
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(GAP)
                    .child(
                        rect().width(Size::flex(1.)).child(
                            Input::new(ticket)
                                .placeholder("Paste a ticket from the other device")
                                .width(Size::fill())
                                .on_pre_key_down(crate::shortcuts::field_keys)
                                .on_submit(pair),
                        ),
                    )
                    .child(
                        Button::new()
                            .outline()
                            .enabled(!busy)
                            .on_press(on_pair)
                            .child("Pair"),
                    ),
            )
            .maybe_child(notice_line)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// What a device row is doing.
#[derive(Clone, Copy, PartialEq)]
enum RowMode {
    Idle,
    Renaming,
    ConfirmingRemove,
}

/// One paired device: its name, how the last sync went, and its actions.
#[derive(PartialEq)]
struct DeviceRow {
    device: Device,
    now: DateTime<Utc>,
    /// Gets the device id and its new name, `None` to clear it.
    on_rename: EventHandler<(String, Option<String>)>,
    /// Gets the device id once the user has confirmed.
    on_remove: EventHandler<String>,
    key: DiffKey,
}

impl DeviceRow {
    fn new(
        device: Device,
        now: DateTime<Utc>,
        on_rename: impl Into<EventHandler<(String, Option<String>)>>,
        on_remove: impl Into<EventHandler<String>>,
    ) -> Self {
        Self {
            device,
            now,
            on_rename: on_rename.into(),
            on_remove: on_remove.into(),
            key: DiffKey::None,
        }
    }
}

impl KeyExt for DeviceRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DeviceRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut mode = use_state(|| RowMode::Idle);
        let mut draft = use_state(String::new);

        let id = self.device.id.clone();
        let saved_name = self.device.name.clone().unwrap_or_default();

        let on_start_rename = move |_: Event<PressEventData>| {
            draft.set(saved_name.clone());
            mode.set(RowMode::Renaming);
        };
        let rename = {
            let id = id.clone();
            let on_rename = self.on_rename.clone();
            move |raw: String| {
                let name = raw.trim();
                mode.set(RowMode::Idle);
                on_rename.call((id.clone(), (!name.is_empty()).then(|| name.to_owned())));
            }
        };
        let on_save_name = {
            let mut rename = rename.clone();
            move |_: Event<PressEventData>| {
                let raw = draft.peek().clone();
                rename(raw);
            }
        };
        let on_back = move |_: Event<PressEventData>| mode.set(RowMode::Idle);
        let on_ask_remove = move |_: Event<PressEventData>| mode.set(RowMode::ConfirmingRemove);
        let on_confirm_remove = {
            let on_remove = self.on_remove.clone();
            move |_: Event<PressEventData>| {
                mode.set(RowMode::Idle);
                on_remove.call(id.clone());
            }
        };

        let colors = theme.read().colors.clone();
        let (status, failed) = status_line(&self.device.status, self.now);
        let status_color = if failed {
            colors.error
        } else {
            colors.text_secondary
        };
        let details = rect()
            .width(Size::flex(1.))
            .spacing(GAP_TIGHT)
            .child(display_name(&self.device))
            .child(label().caption().color(status_color).text(status));
        let row = rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(GAP);

        match *mode.read() {
            RowMode::Idle => row
                .child(details)
                .child(IconButton::new(
                    Icon::Rename,
                    "Rename device",
                    on_start_rename,
                ))
                .child(IconButton::new(
                    Icon::Remove,
                    "Remove device",
                    on_ask_remove,
                )),
            RowMode::Renaming => row
                .child(
                    rect().width(Size::flex(1.)).child(
                        Input::new(draft)
                            .placeholder("Device name")
                            .width(Size::fill())
                            .on_pre_key_down(crate::shortcuts::field_keys)
                            .on_submit(rename),
                    ),
                )
                .child(
                    Button::new()
                        .compact()
                        .filled()
                        .on_press(on_save_name)
                        .child("Save name"),
                )
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .on_press(on_back)
                        .child("Cancel"),
                ),
            RowMode::ConfirmingRemove => row
                .child(details)
                .child(
                    Button::new()
                        .compact()
                        .filled()
                        .on_press(on_confirm_remove)
                        .child("Confirm remove"),
                )
                .child(
                    Button::new()
                        .compact()
                        .outline()
                        .on_press(on_back)
                        .child("Keep"),
                ),
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The device's name, or a short form of its id when it has none.
fn display_name(device: &Device) -> String {
    match &device.name {
        Some(name) => name.clone(),
        None => format!("Device {}", device.id.chars().take(8).collect::<String>()),
    }
}

/// How the last round with the change queue went, and whether it failed.
fn queue_line(status: &QueueStatus, now: DateTime<Utc>) -> (String, bool) {
    let as_peer = PeerStatus {
        last_sync: status.last_sync,
        error: status.error.clone(),
    };
    status_line(&as_peer, now)
}

/// How the last sync with a device went, and whether it failed.
pub(crate) fn status_line(status: &PeerStatus, now: DateTime<Utc>) -> (String, bool) {
    if let Some(error) = &status.error {
        return (format!("Could not sync: {error}"), true);
    }
    let Some(at) = status.last_sync else {
        return ("Not synced yet".into(), false);
    };
    let minutes = (now - at).num_minutes();
    let when = match minutes {
        ..1 => "just now".to_owned(),
        1..60 => format!("{minutes} min ago"),
        60..1440 => format!("{} h ago", minutes / 60),
        _ => format!("on {}", at.format("%Y-%m-%d")),
    };
    (format!("Synced {when}"), false)
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    fn synced(ago: Duration) -> (PeerStatus, DateTime<Utc>) {
        let now = "2026-12-19T12:00:00Z".parse().unwrap();
        let status = PeerStatus {
            last_sync: Some(now - ago),
            error: None,
        };
        (status, now)
    }

    #[test]
    fn the_last_sync_is_told_in_rough_time() {
        for (ago, text) in [
            (Duration::seconds(20), "Synced just now"),
            (Duration::minutes(1), "Synced 1 min ago"),
            (Duration::minutes(59), "Synced 59 min ago"),
            (Duration::minutes(150), "Synced 2 h ago"),
            (Duration::days(3), "Synced on 2026-12-16"),
        ] {
            let (status, now) = synced(ago);
            assert_eq!(status_line(&status, now), (text.to_owned(), false));
        }
    }

    #[test]
    fn a_failure_wins_over_an_older_sync() {
        let (mut status, now) = synced(Duration::minutes(5));
        status.error = Some("did not answer in time".into());

        assert_eq!(
            status_line(&status, now),
            ("Could not sync: did not answer in time".to_owned(), true)
        );
    }

    #[test]
    fn a_clock_ahead_of_ours_still_reads_as_just_now() {
        let (status, now) = synced(Duration::minutes(-3));

        assert_eq!(status_line(&status, now).0, "Synced just now");
    }
}
